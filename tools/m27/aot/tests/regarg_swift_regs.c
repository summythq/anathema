// Helper for regarg_swift_test.swift: t_<fn>_xN(obj) moves x0 into xN and calls the register-argument entry point
// <fn>_xN of libswiftCore (the plain function with its argument in xN), keeping the callee-saved registers the call
// may have clobbered. Build: clang -target arm64-apple-macos14 -O2 -c tests/regarg_swift_regs.c -o /tmp/rsr.o
#define WRAP(fn, n)                                                                                            \
  __asm__(".text\n.p2align 2\n.globl _t_" #fn "_x" #n "\n_t_" #fn "_x" #n ":\n"                              \
          "\tstp x29, x30, [sp, #-96]!\n\tmov x29, sp\n\tstp x19, x20, [sp, #16]\n\tstp x21, x22, [sp, #32]\n" \
          "\tstp x23, x24, [sp, #48]\n\tstp x25, x26, [sp, #64]\n\tstp x27, x28, [sp, #80]\n"                  \
          "\tmov x" #n ", x0\n\tbl _" #fn "_x" #n "\n"                                                         \
          "\tldp x19, x20, [sp, #16]\n\tldp x21, x22, [sp, #32]\n\tldp x23, x24, [sp, #48]\n"                  \
          "\tldp x25, x26, [sp, #64]\n\tldp x27, x28, [sp, #80]\n\tldp x29, x30, [sp], #96\n\tret\n");
#define EACH(f, fn) f(fn, 1) f(fn, 2) f(fn, 3) f(fn, 4) f(fn, 5) f(fn, 6) f(fn, 7) f(fn, 8) f(fn, 9) f(fn, 10) \
                    f(fn, 11) f(fn, 12) f(fn, 13) f(fn, 14) f(fn, 15) f(fn, 19) f(fn, 20) f(fn, 21) f(fn, 22)   \
                    f(fn, 23) f(fn, 24) f(fn, 25) f(fn, 26) f(fn, 27) f(fn, 28)
EACH(WRAP, swift_retain)
EACH(WRAP, swift_release)
EACH(WRAP, swift_bridgeObjectRetain)
EACH(WRAP, swift_bridgeObjectRelease)
