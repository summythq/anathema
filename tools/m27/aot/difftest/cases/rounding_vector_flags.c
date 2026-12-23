// difftest: flags="-O1 -w"
// The exception flags of 64-bit vector operations come from the lanes they use, not from what is in the upper
#include <arm_neon.h>
#include <stdio.h>
#define OP(name, text, hi, lo)                                                                                        \
    do {                                                                                                              \
        uint64x2_t a = {lo, hi}, r;                                                                                   \
        unsigned long f;                                                                                              \
        __asm__ volatile("msr fpsr, xzr\n" text "\n mrs %1, fpsr" : "=&w"(r), "=r"(f) : "w"(a));                      \
        printf("%-22s %016llx flags %lx\n", name, (unsigned long long)r[0], f & 0x9f);                                \
    } while (0)
#define ONES 0x3f8000003f800000ull  /* 1.0, 1.0 */
#define SNAN 0x7fa000007fa00000ull
#define QNAN 0x7fc000007fc00000ull
#define ODD 0x4b8000014b800001ull  /* as an integer it doesn't fit a float */
int main(void) {
    OP("fadd.2s", "fadd %0.2s, %2.2s, %2.2s", SNAN, ONES);
    OP("fmul.2s", "fmul %0.2s, %2.2s, %2.2s", SNAN, ONES);
    OP("fabd.2s", "fabd %0.2s, %2.2s, %2.2s", SNAN, ONES);
    OP("fcmeq.2s", "fcmeq %0.2s, %2.2s, #0.0", SNAN, ONES);
    OP("fcmgt.2s", "fcmgt %0.2s, %2.2s, #0.0", QNAN, ONES);
    OP("scvtf.2s", "scvtf %0.2s, %2.2s", ODD, 0x0000000100000001ull);
    OP("ucvtf.2s", "ucvtf %0.2s, %2.2s", ODD, 0x0000000100000001ull);
    OP("fcvtzs.2s", "fcvtzs %0.2s, %2.2s", QNAN, ONES);
    OP("fcvtzs.4s", "fcvtzs %0.4s, %2.4s", ONES, ONES);
}
