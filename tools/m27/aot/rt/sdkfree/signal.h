/* Darwin signal ABI (x86_64):
 *   struct sigaction  { union {handler, sigaction} ; sigset_t sa_mask(u32); int sa_flags }  16 bytes
 *   siginfo_t         { si_signo si_errno si_code pid uid status; void *si_addr@24; sigval@32; band@40; pad[7] } 104 bytes
 *   stack_t           { void *ss_sp; size_t ss_size; int ss_flags }  24 bytes
 */
#include "_types.h"
#ifndef SDKFREE_SIGNAL_H
#define SDKFREE_SIGNAL_H
#ifdef __cplusplus
extern "C" {
#endif
#define SIGILL 4
#define SIGTRAP 5
#define SIGABRT 6
#define SIGBUS 10
#define SIGSEGV 11
#define SA_ONSTACK 0x0001
#define SA_RESETHAND 0x0004
#define SA_SIGINFO 0x0040
#define SS_DISABLE 0x0004
#define SIG_DFL ((void (*)(int))0)
typedef unsigned int sigset_t;
/* as Darwin's <signal.h> defines them: one bit per signal, signal n at bit n-1 */
#define sigemptyset(set) (*(set) = 0, 0)
#define sigaddset(set, signo) (*(set) |= 1u << ((signo) - 1), 0)
union sigval { int sival_int; void *sival_ptr; };
typedef struct __siginfo {
    int si_signo;
    int si_errno;
    int si_code;
    pid_t si_pid;
    uid_t si_uid;
    int si_status;
    void *si_addr;
    union sigval si_value;
    long si_band;
    unsigned long __pad[7];
} siginfo_t;
struct sigaction {
    union {
        void (*__sa_handler)(int);
        void (*__sa_sigaction)(int, struct __siginfo *, void *);
    } __sigaction_u;
    sigset_t sa_mask;
    int sa_flags;
};
#define sa_handler __sigaction_u.__sa_handler
#define sa_sigaction __sigaction_u.__sa_sigaction
typedef struct { void *ss_sp; size_t ss_size; int ss_flags; } stack_t;
int sigaction(int, const struct sigaction *, struct sigaction *);
int sigaltstack(const stack_t *, stack_t *);
void (*signal(int, void (*)(int)))(int);
#ifdef __cplusplus
}
#endif
#endif
