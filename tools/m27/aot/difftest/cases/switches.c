// difftest: flags=-Os
// A10: jump tables of each entry size, in loops, with the table base set outside, nested, sparse, computed gotos.
#include <stdio.h>
#define N __attribute__((noinline))
static volatile int sink;
#define C1(k) case k: r = r * 31 + (k * 7 ^ x); break;
#define C4(k) C1(k) C1(k + 1) C1(k + 2) C1(k + 3)
#define C16(k) C4(k) C4(k + 4) C4(k + 8) C4(k + 12)
N static long tab8(const unsigned char *p, int n, long x) { long r = 1; for (int i = 0; i < n; i++) switch (p[i]) { C16(0) C16(16) case 40: r ^= x << 3; continue; case 41: return r; case 42: i++; break; default: r--; } return r; }
#define L1(k) case k: r += x / (k + 3) + sink; for (long j = 0; j < (k & 3); j++) { r ^= r << 5; r += j * x; sink = (int)r & 1; } printf("%d,", k); break;
#define L4(k) L1(k) L1(k + 1) L1(k + 2) L1(k + 3)
#define L16(k) L4(k) L4(k + 4) L4(k + 8) L4(k + 12)
#define L64(k) L16(k) L16(k + 16) L16(k + 32) L16(k + 48)
N static long tab16(int v, long x) { long r = 5; switch (v - 1000) { L64(0) default: r = -1; } return r; }
N static long nested(int a, int b, long x) { long r = 0; for (int i = 0; i < 3; i++) switch (a + i) { case 0: switch (b) { C16(0) default: r += 9; } case 1: r += 3; break; case 2: r *= 5; switch (b + i) { C4(0) C4(4) case 9: goto out; } break; case 3: case 4: r -= 11; break; case 5: r = ~r; break; } out: return r; }
N static long threaded(const unsigned char *c, long a) { static const void *const t[] = {&&add, &&mul, &&neg, &&loop, &&end}; long n = 0;
#define NEXT goto *t[*c++]
  NEXT; add: a += 7; NEXT; mul: a *= 3; NEXT; neg: a = -a; NEXT; loop: if (n++ < 5) c -= 3; NEXT; end: return a + n; }
static long f0(long a) { return a + 1; } static long f1(long a) { return a * 2; } static long f2(long a) { return a - 3; }
N static long viafn(int k, long a) { static long (*const t[])(long) = {f0, f1, f2, f1}; return t[k & 3](a); }
int main(void) {
  unsigned char b[64]; for (int i = 0; i < 64; i++) b[i] = (i * 29) & 63;
  for (int n = 0; n < 64; n += 9) printf("%ld ", tab8(b, n, n * 1000 + 1)); puts("");
  for (int v = 995; v < 1070; v++) printf("%ld%c", tab16(v, v * 123456789L), v % 8 ? ' ' : '\n'); puts("");
  for (int a = -3; a < 7; a++) for (int k = -1; k < 17; k++) printf("%ld ", nested(a, k, 77)); puts("");
  unsigned char p[] = {0, 1, 2, 3, 0, 4}; printf("%ld\n", threaded(p, 4)); for (int i = 0; i < 4; i++) printf("%ld ", viafn(i, 10)); puts("");
}
