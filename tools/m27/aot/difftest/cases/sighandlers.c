// difftest:
// Signals without looking at the registers: siginfo fields, masks, nested and restarted handlers, waiting for signals, the exit status of a crash (last).
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <unistd.h>
static volatile sig_atomic_t n, depth, max;
static void info(int s, siginfo_t *i, void *u) { n++; printf("info %d %d mine %d ctx %d\n", s, i->si_signo, i->si_pid == getpid(), u != 0); }
static void nest(int s) { depth++; if (depth > max) max = depth; if (s == SIGUSR1) raise(SIGUSR2); depth--; n++; }
static void alrm(int s) { n++; }
static void *waiter(void *p) { int s = 0; sigwait(p, &s); return (void *)(long)s; }
int main(void) {
  setvbuf(stdout, 0, _IONBF, 0);
  struct sigaction sa = {.sa_sigaction = info, .sa_flags = SA_SIGINFO}, old;
  sigaction(SIGUSR1, &sa, 0); raise(SIGUSR1); kill(getpid(), SIGUSR1);
  sigaction(SIGUSR1, 0, &old); printf("old %d %d\n", old.sa_sigaction == info, old.sa_flags);
  printf("signal() returns it: %d\n", signal(SIGUSR1, nest) == (void (*)(int))info);
  signal(SIGUSR2, nest); n = 0; raise(SIGUSR1); printf("nested %d %d\n", (int)n, (int)max);
  sigset_t m, o; sigemptyset(&m); sigaddset(&m, SIGUSR1); sigprocmask(SIG_BLOCK, &m, &o); n = 0; raise(SIGUSR1);
  sigset_t p; sigpending(&p); printf("blocked %d pending %d\n", (int)n, sigismember(&p, SIGUSR1)); sigsuspend(&o); printf("suspend %d errno %d\n", (int)n, errno);
  pthread_t t; void *r; pthread_create(&t, 0, waiter, &m); pthread_kill(t, SIGUSR1); pthread_join(t, &r); printf("sigwait %ld\n", (long)r);
  struct sigaction al = {.sa_handler = alrm}; sigaction(SIGALRM, &al, 0); n = 0;
  struct itimerval it = {{0, 0}, {0, 20000}}; setitimer(ITIMER_REAL, &it, 0); int fd[2]; pipe(fd); char c; long g = read(fd[0], &c, 1);
  printf("read %ld eintr %d n %d\n", g, errno == EINTR, (int)n);
  for (int k = 0; k < 4; k++) {
    fflush(stdout); pid_t c1 = fork();
    if (!c1) {
      if (k == 0) raise(SIGTERM); if (k == 1) raise(SIGKILL); if (k == 2) __builtin_trap(); if (k == 3) _exit(300);
    }
    int st; waitpid(c1, &st, 0); printf("child %d: signaled %d %d exit %d\n", k, WIFSIGNALED(st), WTERMSIG(st), WEXITSTATUS(st));
  }
  signal(SIGABRT, alrm); n = 0;
  raise(SIGABRT); printf("abrt handler %d\n", (int)n);
}
