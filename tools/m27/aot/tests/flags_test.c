// NZCV across calls and joins. A translated function keeps the flags in registers and writes them to cpu_t only
// before calls and exits, and only when they changed since they were last loaded or stored; these cases check that
// nothing is lost that way: flags set before a call and read after it (a callee that leaves them alone, as outlined
// functions may), flags a callee sets and the caller reads, flags passed through joins with and without a call on
// the way, and all four bits read back with `mrs nzcv`.
// Build: clang -target arm64-apple-macos14 -O1 tests/flags_test.c -o flt (Linux: -isysroot $SDK -fuse-ld=lld)
// Expected output: tests/flags_test.expected
#include <stdio.h>

// f_keep leaves the flags alone, f_cmp sets them from x0 - x1
__asm__(".text\n.p2align 2\n"
        "_f_keep: add x0, x0, #1\n ret\n"
        "_f_cmp: cmp x0, x1\n ret\n"
        // cmp; call a function that keeps the flags; read them
        ".globl _t_keep\n_t_keep: stp x29, x30, [sp, #-16]!\n mov x29, sp\n cmp x0, x1\n bl _f_keep\n mrs x0, nzcv\n"
        " ldp x29, x30, [sp], #16\n ret\n"
        // the callee sets them, two calls that keep them follow
        ".globl _t_callee\n_t_callee: stp x29, x30, [sp, #-16]!\n mov x29, sp\n bl _f_cmp\n bl _f_keep\n bl _f_keep\n"
        " mrs x0, nzcv\n ldp x29, x30, [sp], #16\n ret\n"
        // a join: one path sets them with a call, the other with cmp; then a call that keeps them
        ".globl _t_join\n_t_join: stp x29, x30, [sp, #-16]!\n mov x29, sp\n cbz x2, 1f\n bl _f_cmp\n b 2f\n"
        "1: cmp x0, x1\n2: bl _f_keep\n mrs x0, nzcv\n ldp x29, x30, [sp], #16\n ret\n"
        // a loop: the flags from the callee go round the loop through a join, a call that keeps them each time
        ".globl _t_loop\n_t_loop: stp x29, x30, [sp, #-32]!\n mov x29, sp\n str x19, [sp, #16]\n mov x19, x2\n"
        " bl _f_cmp\n3: bl _f_keep\n sub x19, x19, #1\n cbz x19, 4f\n b 3b\n"
        // cbz/b don't touch the flags: what the first call set is still there
        "4: mrs x0, nzcv\n ldr x19, [sp, #16]\n ldp x29, x30, [sp], #32\n ret\n"
        // a value set with msr goes through a call unchanged
        ".globl _t_msr\n_t_msr: stp x29, x30, [sp, #-16]!\n mov x29, sp\n msr nzcv, x0\n bl _f_keep\n mrs x0, nzcv\n"
        " ldp x29, x30, [sp], #16\n ret\n");

unsigned long t_keep(long a, long b);
unsigned long t_callee(long a, long b);
unsigned long t_join(long a, long b, long which);
unsigned long t_loop(long a, long b, long n);
unsigned long t_msr(unsigned long v);

int main(void) {
  long v[][2] = {{5, 5}, {3, 7}, {7, 3}, {-1, 1}, {0x7fffffffffffffffL, -1}, {(long)0x8000000000000000UL, 1}};
  for (unsigned i = 0; i < sizeof v / sizeof v[0]; i++) {
    long a = v[i][0], b = v[i][1];
    printf("%ld %ld: keep %08lx callee %08lx join-call %08lx join-cmp %08lx loop %08lx\n", a, b, t_keep(a, b) >> 0,
           t_callee(a, b), t_join(a, b, 1), t_join(a, b, 0), t_loop(a, b, 5));
  }
  for (unsigned long n = 0; n < 16; n++) printf("msr %lx -> %08lx\n", n, t_msr(n << 28));
  return 0;
}
