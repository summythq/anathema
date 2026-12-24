// difftest: flags="-O1 -w"
// Vector conversions, roundings and maxima under each rounding mode (FPCR.RMode), and the exception flags of vectors
// that use the lower half of their registers. m27aot translates these another way in a program that reads the flags, so
// the flags are in their own case (rounding_vector_flags.c).
#include <arm_neon.h>
#include <stdio.h>
static volatile float in[] = {0.f, -0.f, .5f, -.5f, 1.5f, 2.5f, -2.5f, .3f, -.3f, 1.f, 2147483648.f, 2147483904.f, 4294967040.f,
                              4294967296.f, -1.f, 8388607.5f, -8388607.5f, 8388608.f, 1e30f, -1e30f, 1e-40f, 1.f / 3, 100.7f, -100.7f};
#define N 24
static void fpcr(unsigned long m) { __asm__ volatile("msr fpcr, %0" : : "r"(m << 22)); }
static void show(const char *what, unsigned long m, uint32x4_t r) {
    fpcr(0);
    printf("%s mode %lu: %08x %08x %08x %08x\n", what, m, r[0], r[1], r[2], r[3]);
    fpcr(m);
}
#define BITS vreinterpretq_u32_f32
#define BITSD vreinterpretq_u32_f64
int main(void) {
    for (unsigned long m = 0; m < 4; m++) {
        fpcr(m);
        for (int i = 0; i < N; i += 4) {
            float32x4_t a = {in[i], in[i + 1], in[i + 2], in[i + 3]}, b = {in[(i + 5) % N], in[(i + 1) % N], in[(i + 9) % N], in[(i + 3) % N]}, r;
            __asm__ volatile("" : "+w"(a), "+w"(b));
            float64x2_t d = vcvt_f64_f32(vget_low_f32(a)), e = vcvt_f64_f32(vget_low_f32(b)), s;
            __asm__ volatile("frintx %0.4s, %1.4s" : "=w"(r) : "w"(a)); show("frintx.4s", m, BITS(r));
            __asm__ volatile("frinti %0.4s, %1.4s" : "=w"(r) : "w"(a)); show("frinti.4s", m, BITS(r));
            __asm__ volatile("frintn %0.4s, %1.4s" : "=w"(r) : "w"(a)); show("frintn.4s", m, BITS(r));
            __asm__ volatile("frintx %0.2d, %1.2d" : "=w"(s) : "w"(d)); show("frintx.2d", m, BITSD(s));
            show("fcvtzs.4s", m, vreinterpretq_u32_s32(vcvtq_s32_f32(a)));
            show("fcvtzu.4s", m, vcvtq_u32_f32(a));
            show("fcvtas.4s", m, vreinterpretq_u32_s32(vcvtaq_s32_f32(a)));
            show("fcvtau.4s", m, vcvtaq_u32_f32(a));
            show("fcvtnu.4s", m, vcvtnq_u32_f32(a));
            __asm__ volatile("frinta %0.4s, %1.4s" : "=w"(r) : "w"(a)); show("frinta.4s", m, BITS(r));
            uint64_t q[4];
            __asm__ volatile("fcvtas %0, %s4\n fcvtau %w1, %s4\n fcvtas %w2, %d5\n fcvtau %3, %d5" : "=&r"(q[0]), "=&r"(q[1]), "=&r"(q[2]), "=&r"(q[3]) : "w"(a), "w"(d));
            show("fcvta scalar", m, (uint32x4_t){(uint32_t)q[0], (uint32_t)q[1], (uint32_t)q[2], (uint32_t)q[3]});
            show("fsub.4s", m, BITS(vsubq_f32(a, a)));
            show("fmls.4s", m, BITS(vfmsq_f32(vmulq_f32(a, a), a, a)));
            show("ucvtf.4s", m, BITS(vcvtq_f32_u32(vreinterpretq_u32_f32(a))));
            show("scvtf.4s", m, BITS(vcvtq_f32_s32(vreinterpretq_s32_f32(a))));
            show("fmax.4s", m, BITS(vmaxq_f32(a, b)));
            show("fmin.4s", m, BITS(vminq_f32(a, b)));
            show("fmaxnm.4s", m, BITS(vmaxnmq_f32(a, b)));
            show("fmax.2d", m, BITSD(vmaxq_f64(d, e)));
            show("fmin.2d", m, BITSD(vminq_f64(d, e)));
            show("fabd.4s", m, BITS(vabdq_f32(a, b)));
        }
    }
}
