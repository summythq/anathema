// The converter with the real Swift runtime behind it.
#include "bridge.h"
#include <dlfcn.h>
#include <string.h>
#include <time.h>
extern const void *swift_getTypeByMangledNameInContext(const char *, size_t, const void *, const void *const *);
static swl_env env;
swl_env *swl_test_env(void) {
    if (env.type_by_name) return &env;
    env.native_object = dlsym(RTLD_DEFAULT, "$sBoN"), env.unknown_object = dlsym(RTLD_DEFAULT, "$sBON");
    env.bridge_object = dlsym(RTLD_DEFAULT, "$sBbN"), env.raw_pointer = dlsym(RTLD_DEFAULT, "$sBpN");
    env.type_by_name = swift_getTypeByMangledNameInContext;
    return &env;
}
void swl_test_convert(const void *md, void *v, int from, int to, int *result, int *reason) {
    const swl_type *t = swl_type_of(swl_test_env(), md);
    *result = swl_convert(&env, t, v, from, to), *reason = swl_reason(t);
}
void swl_test_print(const void *md, char *out, size_t cap) { swl_print(swl_type_of(swl_test_env(), md), out, cap); }
static double now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1e9 + t.tv_nsec; }
// what a hook would do for every value: look the type up, copy, convert if it must
double swl_test_ns(const void *md, const void *v, int from, long loops) {
    char tmp[4096];
    swl_env *e = swl_test_env();
    double t0 = now();
    for (long i = 0; i < loops; i++) {
        const swl_type *t = swl_type_of(e, md);
        if (!swl_is_same(t)) swl_convert_copy(e, t, tmp, v, from, !from);
        __asm__ volatile("" : : "r"(tmp) : "memory");
    }
    return (now() - t0) / loops;
}
double swl_test_build_ns(const void *md) { double t = now(); swl_type_of(swl_test_env(), md); return now() - t; }

// ---- for live.sh: this file is native x86_64 code in a library, the program is translated arm64 ----
#include <mach-o/dyld.h>
static int owner(const void *desc, const void *md) { // the program's own types are those its image describes
    Dl_info i;
    return dladdr(desc, &i) && i.dli_fbase == (void *)_dyld_get_image_header(0) ? SWL_PROGRAM : SWL_FROZEN;
}
void swl_test_live(int wrap) { swl_test_env(); env.owner = owner, env.wrap = wrap; }

// A test program that misreads a value may crash. End quietly then: no crash report on the Mac this runs on.
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/ucontext.h>
#include <unistd.h>
static struct sigaction was_ill;
static void quiet(int sig, siginfo_t *i, void *u) {
#if __x86_64__
    ucontext_t *c = u;
    unsigned long long rip = c->uc_mcontext->__ss.__rip;
    if (sig == SIGILL && was_ill.sa_sigaction) { // m27aot's runtime goes on after some of these
        was_ill.sa_sigaction(sig, i, u);
        if (c->uc_mcontext->__ss.__rip != rip) return;
    }
    if (getenv("SWL_BT")) { // where it was, by frame pointers
        unsigned long long pc = rip, *fp = (void *)c->uc_mcontext->__ss.__rbp;
        for (int n = 0; n < 24; n++) {
            Dl_info d;
            if (dladdr((void *)pc, &d)) fprintf(stderr, "  %s+%llx %s\n", strrchr(d.dli_fname, '/') + 1, pc - (unsigned long long)d.dli_fbase, d.dli_sname ? d.dli_sname : "");
            if ((unsigned long long)fp < 0x1000 || ((unsigned long long)fp & 7)) break;
            pc = fp[1], fp = (void *)fp[0];
        }
    }
#endif
    _exit(9);
}
void swl_test_quiet(void) {
    struct sigaction a = {.sa_sigaction = quiet, .sa_flags = SA_SIGINFO | SA_ONSTACK};
    sigaction(SIGILL, &a, &was_ill);
    int s[] = {SIGSEGV, SIGBUS, SIGTRAP, SIGABRT, SIGFPE};
    for (int k = 0; k < 5; k++) sigaction(s[k], &a, NULL);
}
