// Build: clang -target arm64-apple-macos14 -O1 tests/outlined_kept_test.c -o ok; recompile, run: prints 42 7
// What clang -Oz and Swift's -Osize make: the machine outliner moves instructions that set a callee-saved register into a
// fragment that ends in a call. The caller's call through x20 went to the import x20 held the address of before.
#include <stdio.h>
#include <stdlib.h>
long number[2] = {5, 6};
int other(void) { return 7; }
int (*volatile fn)(void) = other;
int run(void);
__asm__(".text\n.p2align 2\n"
        "_fragment: ldr x20, [x8]\n mov w0, #-42\n b _abs\n"
        ".globl _run\n_run: stp x20, x19, [sp, #-32]!\n stp x29, x30, [sp, #16]\n add x29, sp, #16\n"
        "adrp x20, _abs@GOTPAGE\n ldr x20, [x20, _abs@GOTPAGEOFF]\n adrp x8, _fn@PAGE\n add x8, x8, _fn@PAGEOFF\n"
        "bl _fragment\n mov x19, x0\n blr x20\n add x0, x0, x19, lsl #8\n"
        "ldp x29, x30, [sp, #16]\n ldp x20, x19, [sp], #32\n ret\n");
int main(void) { int r = run(); printf("%d %d\n", r >> 8, r & 255); }
