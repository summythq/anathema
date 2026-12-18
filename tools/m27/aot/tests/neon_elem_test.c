/* NEON "by element" forms, with the digit conversion serde_json's float formatting runs on arm64 first: zmij's
 * to_unshuffled_digits and to_bcd_4x4 (MIT, David Tolnay, after Dougall Johnson), written here in C with the same
 * intrinsics. Its multipliers sit in one vector, so clang emits SQDMULH, MLA and SQDMULH .h by element, which m27aot
 * used to leave as traps.
 * clang -O2 -arch arm64, recompile with m27aot, diff stdout against neon_elem_test.expected (made on arm64 Linux:
 * zig cc -target aarch64-linux-musl -O2, run under qemu-aarch64). Every line also says whether the digits are right. */
#include <arm_neon.h>
#include <stdint.h>
#include <stdio.h>

static const int32_t mul32[4] = {(int32_t)((1ull << 40) / 10000 + 1), 0x10000 - 10000, (int32_t)(((1u << 19) / 100 + 1) << 12),
                                 (1 << 16) - 100};
static const int16_t mul16[8] = {0xce0, (1 << 8) - 10};

/* four numbers below 10000, one per 32-bit lane, to BCD bytes */
__attribute__((noinline)) static uint8x16_t to_bcd_4x4(int32x4_t v, int32x4_t m32, int16x8_t m16) {
  int32x4_t hi = vqdmulhq_laneq_s32(v, m32, 2);
  int16x8_t t = vreinterpretq_s16_s32(vmlaq_laneq_s32(v, hi, m32, 3));
  int16x8_t tens = vqdmulhq_laneq_s16(t, m16, 0);
  return vreinterpretq_u8_s16(vmlaq_laneq_s16(t, tens, m16, 1));
}

/* a value below 10^16 to 16 BCD bytes, in zmij's lane order */
__attribute__((noinline)) static uint8x16_t to_unshuffled_digits(uint64_t value) {
  int32x4_t m32 = vld1q_s32(mul32);
  int16x8_t m16 = vld1q_s16(mul16);
  uint64_t abcdefgh = value / 100000000, ijklmnop = value - abcdefgh * 100000000;
  int32x2_t v = vreinterpret_s32_u64(vcreate_u64((ijklmnop << 32) | abcdefgh));
  int32x2_t abcd_ijkl = vreinterpret_s32_u32(vshr_n_u32(vreinterpret_u32_s32(vqdmulh_laneq_s32(v, m32, 0)), 9));
  int32x2_t four = vmla_laneq_s32(v, abcd_ijkl, m32, 1);
  int32x4_t wide = vreinterpretq_s32_u32(vshll_n_u16(vreinterpret_u16_s32(four), 0));
  return to_bcd_4x4(wide, m32, m16);
}

static void p(const char *n, uint8x16_t v) {
  uint8_t b[16];
  vst1q_u8(b, v);
  printf("%s ", n);
  for (int i = 0; i < 16; i++) printf("%02x", b[i]);
  printf("\n");
}

int main(int argc, char **argv) {
  static const uint64_t vals[] = {0, 1, 9, 10, 99, 100, 9999, 10000, 12345678, 99999999, 100000000, 1234567890123456,
                                  9999999999999999, 4503599627370496, 2220446049250313, 1797693134862315, 5000000000000001};
  for (unsigned i = 0; i < sizeof vals / sizeof *vals; i++) {
    uint64_t x = vals[i] + (uint64_t)argc - 1;
    uint8_t b[16];
    vst1q_u8(b, to_unshuffled_digits(x));
    /* lanes hold efgh abcd mnop ijkl as 32-bit groups, each group's digits low byte last */
    static const int order[16] = {7, 6, 5, 4, 3, 2, 1, 0, 15, 14, 13, 12, 11, 10, 9, 8};
    char s[17];
    for (int k = 0; k < 16; k++) s[k] = '0' + b[order[k]];
    s[16] = 0;
    char want[17];
    snprintf(want, sizeof want, "%016llu", (unsigned long long)x);
    int ok = 1;
    for (int k = 0; k < 16; k++) ok &= s[k] == want[k];
    printf("digits %016llu %s %s\n", (unsigned long long)x, s, ok ? "ok" : "WRONG");
  }

  /* the rest of the saturating by-element group, with the corners that saturate (0x8000 * 0x8000) */
  for (int k = 0; k < 6; k++) {
    int16_t a[8], c[8];
    int32_t a4[4], c4[4];
    for (int i = 0; i < 8; i++) {
      a[i] = (int16_t)(i * 9001 + k * 4099 + argc);
      c[i] = (int16_t)(i * 7919 - k * 1237);
    }
    for (int i = 0; i < 4; i++) {
      a4[i] = (int32_t)(i * 1000000007u + k * 2654435761u + (unsigned)argc);
      c4[i] = (int32_t)(i * 2246822519u - k * 3266489917u);
    }
    if (k == 5) {
      for (int i = 0; i < 8; i++) a[i] = c[i] = INT16_MIN;
      for (int i = 0; i < 4; i++) a4[i] = c4[i] = INT32_MIN;
    }
    int16x8_t A = vld1q_s16(a), C = vld1q_s16(c);
    int32x4_t A4 = vld1q_s32(a4), C4 = vld1q_s32(c4);
    p("sqdmulh8h_7", vreinterpretq_u8_s16(vqdmulhq_laneq_s16(A, C, 7)));
    p("sqdmulh4h_2", vreinterpretq_u8_s16(vcombine_s16(vqdmulh_laneq_s16(vget_low_s16(A), C, 2), vdup_n_s16(0))));
    p("sqrdmulh8h_3", vreinterpretq_u8_s16(vqrdmulhq_laneq_s16(A, C, 3)));
    p("sqdmulh4s_3", vreinterpretq_u8_s32(vqdmulhq_laneq_s32(A4, C4, 3)));
    p("sqrdmulh4s_1", vreinterpretq_u8_s32(vqrdmulhq_laneq_s32(A4, C4, 1)));
    p("sqdmulhs_2", vreinterpretq_u8_s32(vsetq_lane_s32(vqdmulhs_laneq_s32(a4[0], C4, 2), vdupq_n_s32(0), 0)));
    p("sqdmull4s_5", vreinterpretq_u8_s32(vqdmull_laneq_s16(vget_low_s16(A), C, 5)));
    p("sqdmull2_2d_1", vreinterpretq_u8_s64(vqdmull_high_laneq_s32(A4, C4, 1)));
    p("sqdmlal4s_6", vreinterpretq_u8_s32(vqdmlal_laneq_s16(A4, vget_low_s16(A), C, 6)));
    p("sqdmlsl2d_0", vreinterpretq_u8_s64(vqdmlsl_laneq_s32(vreinterpretq_s64_s32(C4), vget_high_s32(A4), C4, 0)));
    p("mla8h_4", vreinterpretq_u8_s16(vmlaq_laneq_s16(A, C, A, 4)));
    p("mul4s_2", vreinterpretq_u8_s32(vmulq_laneq_s32(A4, C4, 2)));
  }
  return 0;
}
