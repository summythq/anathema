/* AES / SHA1 / SHA256 / PMULL: build with clang -O1 -march=armv8.2-a+crypto+sha2+aes -arch arm64, recompile with m27aot, diff stdout against the arm run. */
#include <arm_neon.h>
#include <stdio.h>
#include <stdint.h>
static void p(const char *n, uint8x16_t v) { uint8_t b[16]; vst1q_u8(b, v); printf("%s ", n); for (int i = 0; i < 16; i++) printf("%02x", b[i]); printf("\n"); }
int main(int argc, char **argv) {
  uint8_t a[16], b[16], k[16];
  for (int i = 0; i < 16; i++) { a[i] = (uint8_t)(i * 17 + argc); b[i] = (uint8_t)(i * 29 + 7); k[i] = (uint8_t)(255 - i * 3); }
  uint8x16_t A = vld1q_u8(a), B = vld1q_u8(b), K = vld1q_u8(k);
  for (int r = 0; r < 3; r++) {
    p("aese", A = vaeseq_u8(A, K)); p("aesmc", A = vaesmcq_u8(A));
    p("aesd", B = vaesdq_u8(B, K)); p("aesimc", B = vaesimcq_u8(B));
    uint32x4_t X = vreinterpretq_u32_u8(A), Y = vreinterpretq_u32_u8(B), W = vreinterpretq_u32_u8(K);
    p("s256h", vreinterpretq_u8_u32(vsha256hq_u32(X, Y, W)));
    p("s256h2", vreinterpretq_u8_u32(vsha256h2q_u32(X, Y, W)));
    p("s256su0", vreinterpretq_u8_u32(vsha256su0q_u32(X, Y)));
    p("s256su1", vreinterpretq_u8_u32(vsha256su1q_u32(X, Y, W)));
    p("s1c", vreinterpretq_u8_u32(vsha1cq_u32(X, vgetq_lane_u32(Y, 1), W)));
    p("s1p", vreinterpretq_u8_u32(vsha1pq_u32(X, vgetq_lane_u32(Y, 2), W)));
    p("s1m", vreinterpretq_u8_u32(vsha1mq_u32(X, vgetq_lane_u32(Y, 3), W)));
    printf("s1h %08x\n", vsha1h_u32(vgetq_lane_u32(Y, 0)));
    p("s1su0", vreinterpretq_u8_u32(vsha1su0q_u32(X, Y, W)));
    p("s1su1", vreinterpretq_u8_u32(vsha1su1q_u32(X, Y)));
    poly64x2_t P = vreinterpretq_p64_u8(A), Q = vreinterpretq_p64_u8(B);
    p("pmull", vreinterpretq_u8_p128(vmull_p64(vgetq_lane_p64(P, 0), vgetq_lane_p64(Q, 0))));
    p("pmull2", vreinterpretq_u8_p128(vmull_high_p64(P, Q)));
    p("pmull8", vreinterpretq_u8_p16(vmull_p8(vget_low_p8(vreinterpretq_p8_u8(A)), vget_low_p8(vreinterpretq_p8_u8(B)))));
    p("pmull8h", vreinterpretq_u8_p16(vmull_high_p8(vreinterpretq_p8_u8(A), vreinterpretq_p8_u8(B))));
    K = veorq_u8(K, A);
  }
  return 0;
}
