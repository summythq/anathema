// difftest: flags="-O1 -w"
// Operations stay on their side of a write to FPCR (the rounding mode) or FPSR and of a read of FPSR (the exception flags),
// also when nothing uses their result until later, when both sides do the same operation, and in a loop.
#include <stdio.h>
#include <string.h>
static volatile double one = 1, three = 3;
static unsigned long long bits(double d) { unsigned long long v; memcpy(&v, &d, 8); return v; }
__attribute__((noinline)) static void modes(double a, double b, double *r) {
    double n, u, d, z;
    __asm__ volatile("fdiv %d0, %d4, %d5\n msr fpcr, %6\n fdiv %d1, %d4, %d5\n msr fpcr, %7\n fdiv %d2, %d4, %d5\n msr fpcr, %8\n"
                     "fdiv %d3, %d4, %d5\n msr fpcr, xzr"
                     : "=&w"(n), "=&w"(u), "=&w"(d), "=&w"(z) : "w"(a), "w"(b), "r"(1ul << 22), "r"(2ul << 22), "r"(3ul << 22));
    r[0] = n; r[1] = u; r[2] = d; r[3] = z;
}
__attribute__((noinline)) static unsigned long flags(double a, double b, double *r) {
    double x, y; unsigned long before, after;
    __asm__ volatile("msr fpsr, xzr\n fdiv %d0, %d4, %d5\n mrs %2, fpsr\n msr fpsr, xzr\n fadd %d1, %d4, %d4\n mrs %3, fpsr"
                     : "=&w"(x), "=&w"(y), "=&r"(before), "=&r"(after) : "w"(a), "w"(b));
    r[0] = x; r[1] = y;
    return (before & 0x9f) << 8 | (after & 0x9f);
}
__attribute__((noinline)) static double loop(double a, double b, int n) {
    double s = 0, t;
    for (int i = 0; i < n; i++) {
        __asm__ volatile("msr fpcr, %2\n fdiv %d0, %d3, %d4\n msr fpcr, xzr\n fadd %d1, %d1, %d0" : "=&w"(t), "+w"(s) : "r"((unsigned long)(i & 3) << 22), "w"(a), "w"(b));
    }
    return s;
}
int main(void) {
    double r[4];
    modes(one, three, r);
    printf("1/3 nearest %016llx up %016llx down %016llx to zero %016llx\n", bits(r[0]), bits(r[1]), bits(r[2]), bits(r[3]));
    modes(-one, three, r);
    printf("-1/3 nearest %016llx up %016llx down %016llx to zero %016llx\n", bits(r[0]), bits(r[1]), bits(r[2]), bits(r[3]));
    unsigned long f = flags(one, three, r);
    printf("flags: after 1/3 %lx, after 1+1 %lx (%016llx %016llx)\n", f >> 8, f & 0xff, bits(r[0]), bits(r[1]));
    f = flags(one, 0, r);
    printf("flags: after 1/0 %lx, after 1+1 %lx\n", f >> 8, f & 0xff);
    printf("sum of 1/3 in four modes %016llx\n", bits(loop(one, three, 4)));
}
