// A thread-local variable read through an outlined getter call. LLVM's machine outliner turns the TLV access
// `ldr x9, [x0]; blr x9` into `bl fragment`, the fragment being `ldr x9, [x0]; br x9`. Darwin's convention for the
// getter keeps every register but x0, so the caller goes on with x1, x2, x3 and x21 as they were (KeyEcho read [x1, #8]
// after it). The translation reached the x86 getter dyld put in the descriptor through the generic x86 call, which
// wrote rdx, rcx, r8 and r12 back into x1, x2, x3 and x21: a SIGSEGV at 0xffffffffffffffff on a background thread.
// The fragment is written out here (clang only outlines at -Oz with a matching pattern elsewhere); it is called from
// two places, as an outlined fragment is, on the main thread and on a second one.
// Build: clang -target arm64-apple-macos14 -O1 tests/tlv_outlined_test.c -o tlvo (Linux: -isysroot $SDK -fuse-ld=lld);
//   recompile with each backend, run; the output has to match tests/tlv_outlined_test.expected.
#include <pthread.h>
#include <stdio.h>

__thread long tv = 5;

long t_get(const long *p);
long t_keep(long a, long b, long c);

#ifdef __aarch64__
__asm__(".text\n.p2align 2\n"
        // the outlined fragment: tail call through the thunk in the descriptor
        "_tlv_fragment: ldr x9, [x0]\n br x9\n"
        // p[1] * 1000 + tv: p in x1 across the call, the caller reads [x1, #8] after it
        ".globl _t_get\n_t_get: stp x29, x30, [sp, #-16]!\n mov x29, sp\n mov x1, x0\n"
        " adrp x0, _tv@TLVPPAGE\n ldr x0, [x0, _tv@TLVPPAGEOFF]\n bl _tlv_fragment\n"
        " ldr x0, [x0]\n ldr x9, [x1, #8]\n mov x10, #1000\n madd x0, x9, x10, x0\n"
        " ldp x29, x30, [sp], #16\n ret\n"
        // x1, x2 and x21 across the call: returns a + b + c + tv, the three kept in registers the getter must not touch
        ".globl _t_keep\n_t_keep: stp x29, x30, [sp, #-32]!\n str x21, [sp, #16]\n mov x29, sp\n"
        " mov x21, x2\n mov x2, x1\n mov x1, x0\n"
        " adrp x0, _tv@TLVPPAGE\n ldr x0, [x0, _tv@TLVPPAGEOFF]\n bl _tlv_fragment\n"
        " ldr x0, [x0]\n add x0, x0, x1\n add x0, x0, x2\n add x0, x0, x21\n"
        " ldr x21, [sp, #16]\n ldp x29, x30, [sp], #32\n ret\n");
#else
// the same in C, for the native x86_64 reference output
long t_get(const long *p) { return p[1] * 1000 + tv; }
long t_keep(long a, long b, long c) { return a + b + c + tv; }
#endif

static void *worker(void *arg) {
    (void)arg;
    tv = 7;
    long a[2] = {0, 42};
    printf("2 %ld %ld\n", t_get(a), t_keep(100, 20000, 3000000));
    return NULL;
}

int main(void) {
    long a[2] = {0, 3};
    printf("1 %ld %ld\n", t_get(a), t_keep(100, 20000, 3000000));
    pthread_t t;
    pthread_create(&t, NULL, worker, NULL);
    pthread_join(t, NULL);
    printf("3 %ld\n", tv);
    return 0;
}
