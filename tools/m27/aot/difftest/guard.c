// Linked into every program run.py and gen.py build, on both sides: a crash ends the program with 128 + the signal, so
// that it is compared like any other exit and macOS doesn't write a crash report for it. A program that installs
// handlers of its own replaces these.
#include <signal.h>
#include <string.h>
#include <unistd.h>
static char stack[65536];
static struct sigaction was[32]; // m27aot's crash report, in a translated program
static void crashed(int sig, siginfo_t *si, void *uc) {
    char b[] = "difftest: crashed, signal 00\n";
    b[sizeof b - 4] += sig / 10, b[sizeof b - 3] += sig % 10;
    write(2, b, sizeof b - 1);
    if (was[sig].sa_flags & SA_SIGINFO) was[sig].sa_sigaction(sig, si, uc);
    _exit(128 + sig);
}
__attribute__((constructor)) static void guard(void) {
    static const int sigs[] = {SIGSEGV, SIGBUS, SIGILL, SIGTRAP, SIGABRT, SIGFPE, SIGSYS};
    stack_t ss = {.ss_sp = stack, .ss_size = sizeof stack};
    sigaltstack(&ss, 0);
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = crashed, sa.sa_flags = SA_SIGINFO | SA_ONSTACK;
    for (unsigned i = 0; i < sizeof sigs / sizeof *sigs; i++) sigaction(sigs[i], &sa, &was[sigs[i]]);
}
