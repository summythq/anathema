// difftest: flags=-O1 backends=cranelift
// E5: a SA_SIGINFO handler's ucontext_t is arm64's: its size, the fault address, a frame record chain to walk, and going
// on in a function of the program by setting the pc. (Moving the pc past the faulting instruction can't be translated:
// the program then dies of the signal, with a message. The C backend keeps fp in a C variable: no chain there.)
#include <signal.h>
#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/ucontext.h>
static char *bad; static jmp_buf jb; static volatile int calls;
__attribute__((noinline)) static void recover(long a, long b, double d, char *s) { printf("recover %#lx %ld %g %s\n", a, b, d, s); longjmp(jb, 1); }
static void h(int sig, siginfo_t *si, void *v) {
  ucontext_t *u = v; _STRUCT_ARM_THREAD_STATE64 *s = &u->uc_mcontext->__ss; calls++;
  unsigned long sp = __darwin_arm_thread_state64_get_sp(*s), *fp = (unsigned long *)__darwin_arm_thread_state64_get_fp(*s); int n = 0;
  while (fp && n < 100 && !((unsigned long)fp & 7)) n++, fp = (unsigned long *)*fp;
  printf("sig %d addr %d far %d size %d sp&15 %lu frames %d\n", sig, (char *)si->si_addr == bad, (char *)u->uc_mcontext->__es.__far == bad, u->uc_mcsize == sizeof *u->uc_mcontext && sizeof *u->uc_mcontext == 816, sp & 15, n > 1 && n < 100);
  s->__x[0] = 0xabc; s->__x[1] = -7; s->__x[2] = (unsigned long)"text"; double d = 2.5; memcpy(&u->uc_mcontext->__ns.__v[0], &d, 8);
  __darwin_arm_thread_state64_set_pc_fptr(*s, (void *)recover);
}
__attribute__((noinline)) static int load(char *p, int k) { return p[k]; }
__attribute__((noinline)) static int deeper(char *p) { return load(p, 0) + 1; }
int main(void) { setvbuf(stdout, 0, _IOLBF, 0); bad = mmap(0, 16384, PROT_NONE, MAP_ANON | MAP_PRIVATE, -1, 0); struct sigaction sa = {.sa_sigaction = h, .sa_flags = SA_SIGINFO | SA_NODEFER}; sigaction(SIGBUS, &sa, 0), sigaction(SIGSEGV, &sa, 0);
  for (volatile int i = 0; i < 3; i++) { if (i == 1) { stack_t ss = {.ss_sp = malloc(65536), .ss_size = 65536}; sigaltstack(&ss, 0); sa.sa_flags |= SA_ONSTACK; sigaction(SIGBUS, &sa, 0), sigaction(SIGSEGV, &sa, 0); }
    if (!setjmp(jb)) printf("not reached %d\n", deeper(bad)); else printf("back %d\n", calls); } }
