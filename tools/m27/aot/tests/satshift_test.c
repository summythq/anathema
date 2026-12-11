/* Saturating shifts (imm/reg), rounding shifts, SQ(R)DMULH and the QC flag: clang -O2 -arch arm64, recompile with m27aot, diff stdout against the arm run. */
#include <arm_neon.h>
#include <stdio.h>
#include <stdint.h>
static void p(const char *n, uint8x16_t v) { uint8_t b[16]; vst1q_u8(b, v); printf("%s ", n); for (int i = 0; i < 16; i++) printf("%02x", b[i]); printf("\n"); }
static inline uint8x16_t vreinterpretq_u8_u8(uint8x16_t x) { return x; }
#define P(n, e) p(n, vreinterpretq_u8_##e)
int main(int argc, char **argv) {
  for (int k = 0; k < 8; k++) {
    uint8_t a[16], b[16];
    for (int i = 0; i < 16; i++) { a[i] = (uint8_t)(i * 37 + k * 91 + argc); b[i] = (uint8_t)((i * 5 + k * 3) % 40 - 20); }
    if (k == 7) for (int i = 0; i < 16; i++) a[i] = i & 1 ? 0x80 : 0x00;
    uint8x16_t A = vld1q_u8(a), B = vld1q_u8(b);
    int16x8_t S = vreinterpretq_s16_u8(A), T = vreinterpretq_s16_u8(B); int32x4_t S4 = vreinterpretq_s32_u8(A);
    P("uqshl8h4", u16(vqshlq_n_u16(vreinterpretq_u16_u8(A), 4)));
    P("sqshl8h9", s16(vqshlq_n_s16(S, 9)));
    P("sqshlu4s3", u32(vqshluq_n_s32(S4, 3)));
    P("uqshl16b7", u8(vqshlq_n_u8(A, 7)));
    P("sqshl2d40", s64(vqshlq_n_s64(vreinterpretq_s64_u8(A), 40)));
    P("sqdmulh8h", s16(vqdmulhq_s16(S, T)));
    P("sqdmulh8h_min", s16(vqdmulhq_s16(vdupq_n_s16(-32768), vdupq_n_s16(-32768))));
    P("sqrdmulh4s", s32(vqrdmulhq_s32(S4, vreinterpretq_s32_u8(B))));
    P("sqdmulh2s", s32(vcombine_s32(vqdmulh_s32(vget_low_s32(S4), vget_high_s32(S4)), vdup_n_s32(0))));
    P("sqshl8h_reg", s16(vqshlq_s16(S, vreinterpretq_s16_s8(vreinterpretq_s8_u8(B)))));
    P("uqshl16b_reg", u8(vqshlq_u8(A, vreinterpretq_s8_u8(B))));
    P("sqrshl4s", s32(vqrshlq_s32(S4, vreinterpretq_s32_s8(vandq_s8(vreinterpretq_s8_u8(B), vdupq_n_s8(0x9f))))));
    P("uqrshl8h", u16(vqrshlq_u16(vreinterpretq_u16_u8(A), vreinterpretq_s16_u8(B))));
    P("srshl16b", s8(vrshlq_s8(vreinterpretq_s8_u8(A), vreinterpretq_s8_u8(B))));
    P("urshl2d", u64(vrshlq_u64(vreinterpretq_u64_u8(A), vdupq_n_s64(-(k * 9)))));
    printf("qc %d\n", (int)((__builtin_arm_rsr64("fpsr") >> 27) & 1));
  }
  return 0;
}
