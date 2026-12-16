// Tail calls through a register (`br xN`, which m27aot cannot resolve: it goes through aot_icall) must not grow the
// native stack: clang's C backend turns `aot_icall(c, x); return;` into a jump, and the Cranelift backend has to
// as well. A million hops on a thread with the default 512 KiB stack; a growing stack dies with SIGBUS (seen: Music).
// Build: clang -target arm64-apple-macos14 -O2 tests/tailcall_test.c -o tct (Linux: -isysroot $SDK -fuse-ld=lld)
// Expected output: "hops 1000000 acc 500000500000" twice (main thread, then a secondary thread).
#include <pthread.h>
#include <stdio.h>

typedef long (*step_t)(long n, long acc);
static long ping(long n, long acc);
static long pong(long n, long acc);
static step_t volatile tab[2] = {ping, pong};

__attribute__((noinline)) static long ping(long n, long acc) {
  if (n == 0) return acc;
  step_t f = tab[n & 1];
  return f(n - 1, acc + n);
}
__attribute__((noinline)) static long pong(long n, long acc) {
  if (n == 0) return acc;
  step_t f = tab[(n + 1) & 1];
  return f(n - 1, acc + n);
}

static void *run(void *arg) {
  (void)arg;
  long r = tab[0](1000000, 0);
  printf("hops 1000000 acc %ld\n", r);
  return 0;
}

int main(void) {
  run(0);
  pthread_t t;
  pthread_create(&t, 0, run, 0);
  pthread_join(t, 0);
  return 0;
}
