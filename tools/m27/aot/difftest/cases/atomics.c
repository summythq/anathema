// difftest: flags=-O2
// Atomics of each size, LSE and the exclusive loops, 128-bit pairs, and threads that depend on them.
#include <libkern/OSAtomic.h>
#include <os/lock.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#define T(ty, name) static _Atomic ty a_##name; __attribute__((noinline)) static void t_##name(ty v) { \
  ty r[12]; atomic_store(&a_##name, (ty)-3); r[0] = atomic_fetch_add(&a_##name, v); r[1] = atomic_fetch_sub_explicit(&a_##name, (ty)7, memory_order_acquire); \
  r[2] = atomic_fetch_and_explicit(&a_##name, (ty)0x5a5a5a5a5a5a5a5a, memory_order_relaxed); r[3] = atomic_fetch_or(&a_##name, v); r[4] = atomic_fetch_xor_explicit(&a_##name, (ty)-1, memory_order_release); \
  r[5] = atomic_exchange(&a_##name, (ty)200); ty e = 200; r[6] = atomic_compare_exchange_strong(&a_##name, &e, (ty)-100); r[7] = atomic_compare_exchange_strong(&a_##name, &e, v); r[8] = e; \
  r[9] = __atomic_fetch_max((ty *)&a_##name, (ty)5, 5); r[10] = __atomic_fetch_min((ty *)&a_##name, (ty)-9, 5); r[11] = atomic_load_explicit(&a_##name, memory_order_acquire); \
  printf(#name); for (int i = 0; i < 12; i++) printf(" %lld", (long long)r[i]); puts(""); }
T(signed char, i8) T(unsigned char, u8) T(short, i16) T(unsigned short, u16) T(int, i32) T(unsigned, u32) T(long, i64) T(unsigned long, u64)
typedef struct { long a, b; } __attribute__((aligned(16))) pair;
static _Atomic pair pr; static _Atomic __int128 big;
static _Atomic long c1; static long c2, c3; static os_unfair_lock ul = OS_UNFAIR_LOCK_INIT; static atomic_flag fl = ATOMIC_FLAG_INIT; static _Atomic double dbl;
static void *w(void *p) { for (int i = 0; i < 20000; i++) {
  atomic_fetch_add_explicit(&c1, 1, memory_order_relaxed);
  long x; int st; __asm__ volatile("1: ldaxr %0, %2\n add %0, %0, #1\n stlxr %w1, %0, %2\n cbnz %w1, 1b" : "=&r"(x), "=&r"(st), "+Q"(c2));
  long y; __asm__ volatile("prfm pstl1strm, %2\n1: ldxr %0, %2\n sub %0, %0, #2\n stxr %w1, %0, %2\n cbnz %w1, 1b" : "=&r"(y), "=&r"(st), "+Q"(c2));
  os_unfair_lock_lock(&ul); c3++; os_unfair_lock_unlock(&ul);
  while (atomic_flag_test_and_set_explicit(&fl, memory_order_acquire)) ; c3 += 2; atomic_flag_clear_explicit(&fl, memory_order_release);
  pair e = atomic_load(&pr), n; do { n = (pair){e.a + 1, e.b - 1}; } while (!atomic_compare_exchange_weak(&pr, &e, n));
  double d = atomic_load(&dbl); while (!atomic_compare_exchange_weak(&dbl, &d, d + 0.5)) ; } return 0; }
int main(void) {
  t_i8(100); t_u8(100); t_i16(30000); t_u16(40000); t_i32(2000000000); t_u32(3000000000u); t_i64(1L << 62); t_u64(3UL << 62);
  big = ((__int128)5 << 64) | 9; __int128 o = atomic_exchange(&big, (__int128)-2), e = -2; int ok = atomic_compare_exchange_strong(&big, &e, 77), no = atomic_compare_exchange_strong(&big, &e, 78);
  printf("128 %lx %lx %d %d %ld\n", (long)(o >> 64), (long)o, ok, no, (long)big);
  pthread_t t[6]; for (int i = 0; i < 6; i++) pthread_create(&t[i], 0, w, 0); for (int i = 0; i < 6; i++) pthread_join(t[i], 0);
  pair p = pr; printf("%ld %ld %d %ld %ld %.1f\n", (long)c1, c2, c3 >= 120000 && c3 <= 360000, p.a, p.b, (double)dbl);
  int q; long l1 = 5; __asm__ volatile("clrex\n stxr %w0, %1, %2" : "=&r"(q), "+r"(l1), "+Q"(c2)); printf("stxr without ldxr %d\n", q);
}
