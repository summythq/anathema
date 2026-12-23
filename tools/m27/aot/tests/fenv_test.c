// fenv.h on translated arm64 code: arm64's FE_* values, fenv_t and rounding modes differ from x86_64's,
// and FPCR/FPSR (mrs/msr) must follow the same state. Only observable results are printed, so the output is the
// same on any aarch64 (fenv_test.expected is from an aarch64 run, see the PR).
#include <fenv.h>
#include <float.h>
#include <math.h>
#include <stdio.h>
#include <string.h>

#pragma STDC FENV_ACCESS ON

static volatile double one = 1.0, three = 3.0, zero = 0.0, big = 1e308, tiny = 1e-308, small = 1e-10, two5 = 2.5,
                       mtwo5 = -2.5, two = 2.0, mone = -1.0, qnan = NAN;
static volatile int odd = 16777217;

static unsigned long long bits(double d) {
    unsigned long long u;
    memcpy(&u, &d, 8);
    return u;
}
static unsigned fbits(float f) {
    unsigned u;
    memcpy(&u, &f, 4);
    return u;
}
static unsigned long long get_fpcr(void) {
    unsigned long long v;
    __asm__ volatile("mrs %0, fpcr" : "=r"(v));
    return v;
}
static void set_fpcr(unsigned long long v) { __asm__ volatile("msr fpcr, %0" : : "r"(v)); }
static unsigned long long get_fpsr(void) {
    unsigned long long v;
    __asm__ volatile("mrs %0, fpsr" : "=r"(v));
    return v;
}
static void flags(const char *what) {
    int f = fetestexcept(FE_INVALID | FE_DIVBYZERO | FE_OVERFLOW | FE_UNDERFLOW | FE_INEXACT);
    printf("%-14s%s%s%s%s%s%s\n", what, f & FE_INVALID ? " invalid" : "", f & FE_DIVBYZERO ? " divbyzero" : "",
           f & FE_OVERFLOW ? " overflow" : "", f & FE_UNDERFLOW ? " underflow" : "", f & FE_INEXACT ? " inexact" : "",
           f ? "" : " none");
}
static void clear(void) { feclearexcept(FE_INVALID | FE_DIVBYZERO | FE_OVERFLOW | FE_UNDERFLOW | FE_INEXACT); }

static const struct {
    const char *name;
    int mode;
} modes[] = { { "nearest", FE_TONEAREST }, { "upward", FE_UPWARD }, { "downward", FE_DOWNWARD }, { "towardzero", FE_TOWARDZERO } };

int main(void) {
    printf("FE_INVALID %#x FE_DIVBYZERO %#x FE_OVERFLOW %#x FE_UNDERFLOW %#x FE_INEXACT %#x\n", FE_INVALID, FE_DIVBYZERO,
           FE_OVERFLOW, FE_UNDERFLOW, FE_INEXACT);
    printf("FE_TONEAREST %#x FE_UPWARD %#x FE_DOWNWARD %#x FE_TOWARDZERO %#x\n", FE_TONEAREST, FE_UPWARD, FE_DOWNWARD,
           FE_TOWARDZERO);

    for (unsigned i = 0; i < sizeof modes / sizeof modes[0]; i++) {
        int r = fesetround(modes[i].mode);
        printf("%s: set %d get %s FLT_ROUNDS %d fpcr.rmode %llx\n", modes[i].name, r,
               fegetround() == modes[i].mode ? "same" : "differs", FLT_ROUNDS, (get_fpcr() >> 22) & 3);
        printf("  1/3 %016llx -1/3 %016llx (float)1/3 %08x sqrt2 %016llx (float)16777217 %08x\n", bits(one / three),
               bits(-one / three), fbits((float)(one / three)), bits(sqrt(two)), fbits((float)odd));
        printf("  rint 2.5 %g -2.5 %g nearbyint 2.5 %g lrint -2.5 %ld\n", rint(two5), rint(mtwo5), nearbyint(two5),
               lrint(mtwo5));
    }
    fesetround(FE_TONEAREST);
    int bad = fesetround(12345);
    printf("fesetround(12345) %s, mode %s\n", bad ? "fails" : "succeeds", fegetround() == FE_TONEAREST ? "kept" : "changed");

    clear();
    flags("cleared");
    volatile double d;
    d = one / three;
    flags("1/3");
    clear();
    d = one / zero;
    flags("1/0");
    clear();
    d = zero / zero;
    flags("0/0");
    clear();
    d = big * big;
    flags("big*big");
    clear();
    d = tiny * tiny;
    flags("tiny*tiny");
    clear();
    d = sqrt(mone);
    flags("sqrt(-1)");
    clear();
    volatile int n = (int)big;
    flags("(int)1e308");
    clear();
    d = fmax(one, qnan);
    flags("fmax(1,nan)");
    clear();
    n = qnan < one;
    flags("nan<1");
    clear();
    n = qnan == one;
    flags("nan==1");
    clear();
    n = one > zero && qnan > one;
    flags("1>0&&nan>1");
    clear();
    n = one < zero && qnan > one;
    flags("1<0&&nan>1");
    (void)d;
    (void)n;

    clear();
    feraiseexcept(FE_OVERFLOW | FE_INEXACT);
    flags("raise o|x");
    printf("fpsr flags %llx\n", get_fpsr() & 0x1f);
    fexcept_t fx;
    fegetexceptflag(&fx, FE_INVALID | FE_DIVBYZERO | FE_OVERFLOW | FE_UNDERFLOW | FE_INEXACT);
    clear();
    fesetexceptflag(&fx, FE_OVERFLOW);
    flags("setflag o");

    fenv_t e;
    clear();
    fesetround(FE_UPWARD);
    d = one / three;
    fegetenv(&e);
    // field names are the same on Apple (u64 fpsr, fpcr) and Linux (u32 fpcr, fpsr)
    unsigned long long env_rmode = (e.__fpcr >> 22) & 3, env_flags = e.__fpsr & 0x1f;
    printf("fegetenv: rmode %llx flags %llx\n", env_rmode, env_flags);
    fesetround(FE_TONEAREST);
    clear();
    fesetenv(&e);
    printf("fesetenv: mode %s\n", fegetround() == FE_UPWARD ? "upward" : "other");
    flags("  flags");

    printf("feholdexcept %d\n", feholdexcept(&e));
    flags("  held");
    d = one / zero;
    feupdateenv(&e);
    flags("feupdateenv");

    fesetenv(FE_DFL_ENV);
    printf("FE_DFL_ENV: mode %s\n", fegetround() == FE_TONEAREST ? "nearest" : "other");
    flags("  flags");

    d = tiny * small;
    printf("denormal %016llx\n", bits(d));
#ifdef __APPLE__
    fesetenv(FE_DFL_DISABLE_DENORMS_ENV);
#else
    set_fpcr(get_fpcr() | 0x01000000);
#endif
    printf("fz: fpcr.fz %llx\n", (get_fpcr() >> 24) & 1);
    d = tiny * small;
    printf("  flushed %016llx\n", bits(d));
    fesetenv(FE_DFL_ENV);
    printf("after FE_DFL_ENV fpcr.fz %llx\n", (get_fpcr() >> 24) & 1);

    set_fpcr((get_fpcr() & ~0xc00000ull) | 0xc00000);
    printf("msr rz: fegetround %s, 1/3 %016llx\n", fegetround() == FE_TOWARDZERO ? "towardzero" : "other",
           bits(one / three));
    fesetround(FE_DOWNWARD);
    printf("fesetround down: fpcr.rmode %llx\n", (get_fpcr() >> 22) & 3);
    fesetround(FE_TONEAREST);
    clear();
    d = one / three;
    printf("fpsr after 1/3 %llx\n", get_fpsr() & 0x1f);
    return 0;
}
