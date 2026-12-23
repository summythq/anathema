// What Go's runtime does with the pcs it saves, without Go: a translated program with a __go_buildinfo section is a
// Go program to m27aot. Go saves a call's return address (gobuf.pc) and later branches to it: morestack saves the
// caller's, and gogo resumes it after newstack ran on another stack; a goroutine switch resumes a goroutine at the
// return site of its last call, with none of its frames left on the native stack. And Go's signal handlers run on
// the signal stack (sigaltstack, SA_ONSTACK) and check that their sp is on it.
//  1: morestack: t_f is resumed at the return site of its `bl t_morestack` (its frame is a few calls up), restarts
//  2: two contexts switching on two stacks: a branch to a return site whose frames are gone, and a `ret` to a pc whose
//     frame is gone (t_run returns into main after main itself was unwound)
//  3: a signal handler's locals are on the signal stack
//  4: goexit: a goroutine's function returns to goexit + 4, which is goexit's `bl goexit1` (Go's newproc1 sets that lr
//     for every goroutine), neither a function start nor a return site
//  5: `ret x1`: a jump to x1 that keeps x30, the tail call of Go's wrapper for a method of an embedded interface
//     (irbis-zen: webview.(*requestFinalizer).URL). Lifted as a plain return it skipped the method: the caller got
//     its own x2 back as the error word, and fmt crashed printing that "error".
// main has a stack canary (the itab array of case 5, -fstack-protector-strong is the default): a frame pointer or
// frame that some case leaves wrong ends the program in __stack_chk_fail instead of exit 0.
// Build: clang -target arm64-apple-macos14 -O1 tests/go_resume_test.c -o grt (Linux: -isysroot $SDK -fuse-ld=lld);
//   recompile with each backend, run; the output has to match tests/go_resume_test.expected.
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// what makes this a Go program to m27aot (Program::go, the runtime's aot_is_go)
__attribute__((used, section("__DATA,__go_buildinfo"))) const char buildinfo[32] = "\xff Go buildinf:";

typedef struct { long pc, sp, lr, ctxt, bp; } gobuf;
int need = 1;
gobuf gb;
long t_f(long x);
void t_gogo(gobuf *g);
void t_swap(gobuf *save, gobuf *to);
// Go has no callee-saved registers, and t_swap saves none: nothing may live in one across it (apple's clang 21 kept a
// pointer into trace in x19, which the other context had changed)
#define KEEPS_NONE __asm__ volatile("" ::: "x19", "x20", "x21", "x22", "x23", "x24", "x25", "x26", "x27", "x28")
#define t_swap(save, to) do { KEEPS_NONE; t_swap(save, to); KEEPS_NONE; } while (0)
long t_leaf(long x) { return x + 1; }

void t_newstack(void) {
  need = 0;     // "the stack is bigger now"
  t_gogo(&gb);  // back to t_f's return site: never returns
  abort();
}

__asm__(".text\n.p2align 2\n"
        // long t_f(long x): 2x + 1, after one trip through "morestack"
        ".globl _t_f\n_t_f:\n"
        "Lstart: adrp x9, _need@PAGE\n ldr w10, [x9, _need@PAGEOFF]\n cbnz w10, Lmore\n"
        " stp x29, x30, [sp, #-16]!\n mov x29, sp\n add x0, x0, x0\n bl _t_leaf\n ldp x29, x30, [sp], #16\n ret\n"
        "Lmore: mov x3, x30\n bl _t_morestack\n b Lstart\n"
        // saves the caller's return site, sp, lr, x0 and fp, then runs newstack on its frame
        "_t_morestack: adrp x9, _gb@PAGE\n add x9, x9, _gb@PAGEOFF\n str x30, [x9]\n mov x10, sp\n str x10, [x9, #8]\n"
        " str x3, [x9, #16]\n str x0, [x9, #24]\n str x29, [x9, #32]\n stp x29, x30, [sp, #-16]!\n mov x29, sp\n bl _t_newstack\n brk #1\n"
        // void t_gogo(gobuf *g): sp, lr, fp, x0 from it, then a branch to its pc. Go's gogo restores fp (gobuf.bp) too;
        // without it t_f's epilogue gave main t_morestack's fp, and main's stack canary was read from the wrong frame
        ".globl _t_gogo\n_t_gogo: ldr x1, [x0, #8]\n mov sp, x1\n ldr x30, [x0, #16]\n ldr x29, [x0, #32]\n ldr x1, [x0]\n"
        " ldr x0, [x0, #24]\n br x1\n"
        // void t_swap(gobuf *save, gobuf *to): save the caller's return site, sp and fp; go on where `to` was saved
        ".globl _t_swap\n_t_swap: str x30, [x0]\n mov x9, sp\n str x9, [x0, #8]\n str x29, [x0, #16]\n"
        " ldr x9, [x1, #8]\n mov sp, x9\n ldr x29, [x1, #16]\n ldr x9, [x1]\n mov x0, #0\n br x9\n"
        // goexit as Go's: a nop, then the call a returning goroutine function lands on
        ".globl _t_goexit\n_t_goexit: nop\n bl _t_exit1\n brk #1\n"
        // a goroutine's first function, entered with lr = goexit + 4 (newproc1, gostartcall)
        // long t_m(long x): 3x, and x2 = 0 (the error word of a Go (T, error) result)
        ".globl _t_m\n_t_m: add x0, x0, x0, lsl #1\n mov x2, #0\n ret\n"
        // the wrapper: the method from the "itab" in x1, then `ret x1` into it
        ".globl _t_wrap\n_t_wrap: ldr x1, [x1]\n ret x1\n"
        // long t_call5(long x, void *itab): calls the wrapper with x2 = 99; x0 + x2 after it (3x when the method ran)
        ".globl _t_call5\n_t_call5: stp x29, x30, [sp, #-16]!\n mov x29, sp\n mov x2, #99\n"
        " adrp x9, _t_wrap@PAGE\n add x9, x9, _t_wrap@PAGEOFF\n blr x9\n add x0, x0, x2\n ldp x29, x30, [sp], #16\n ret\n"
        ".globl _t_spawn\n_t_spawn: adrp x30, _t_goexit@PAGE\n add x30, x30, _t_goexit@PAGEOFF\n add x30, x30, #4\n b _g3_body\n");

static gobuf g1, g2;
static long trace[8];
static int nt;

static void g2_body(void) {
  trace[nt++] = 20;
  t_swap(&g2, &g1);  // back to t_run: its frame is still on the native stack
  trace[nt++] = 21;  // resumed with no frame of ours on the native stack
  t_swap(&g2, &g1);  // back to t_run, whose frames are gone too
  abort();
}

__attribute__((noinline)) static long t_run(void) {
  static char stack[64 << 10] __attribute__((aligned(16)));
  g2.pc = (long)g2_body;
  g2.sp = (long)(stack + sizeof stack);
  g2.lr = 0;
  trace[nt++] = 10;
  t_swap(&g1, &g2);
  trace[nt++] = 11;
  t_swap(&g1, &g2);
  trace[nt++] = 12;
  return nt;
}

static gobuf gm, g3, gx;
void t_spawn(void);
long t_m(long x);
long t_call5(long x, void *itab);
void g3_body(void) { trace[nt++] = 31; }  // returns: to goexit + 4
void t_exit1(void) {
  trace[nt++] = 32;
  t_swap(&gx, &gm);  // "schedule": back to t_run2, whose frames are gone
  abort();
}

__attribute__((noinline)) static long t_run2(void) {
  static char stack[64 << 10] __attribute__((aligned(16)));
  nt = 0;
  g3.pc = (long)t_spawn;
  g3.sp = (long)(stack + sizeof stack);
  trace[nt++] = 30;
  t_swap(&gm, &g3);
  trace[nt++] = 33;
  return nt;
}

static char altstack[64 << 10];
static volatile int on_alt = -1;
static void handler(int sig) {
  char here;
  (void)sig;
  on_alt = &here >= altstack && &here < altstack + sizeof altstack;
}

int main(void) {
  printf("1 %ld\n", t_f(20));
  long n = t_run();
  printf("2 %ld:", n);
  for (int i = 0; i < nt; i++) printf(" %ld", trace[i]);
  printf("\n");
  stack_t ss = {altstack, sizeof altstack, 0};
  sigaltstack(&ss, NULL);
  struct sigaction sa;
  memset(&sa, 0, sizeof sa);
  sa.sa_handler = handler;
  sa.sa_flags = SA_ONSTACK;
  sigaction(SIGUSR1, &sa, NULL);
  raise(SIGUSR1);
  printf("3 %d\n", on_alt);
  n = t_run2();
  printf("4 %ld:", n);
  for (int i = 0; i < nt; i++) printf(" %ld", trace[i]);
  printf("\n");
  void *itab[1] = {(void *)t_m};
  printf("5 %ld\n", t_call5(7, itab));
  return 0;
}
