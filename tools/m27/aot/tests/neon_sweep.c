// The driver of tests/neon_sweep.py: runs every instruction of ops.S (one per function; registers 1 to 4 only) on the same
// inputs and prints a hash of everything it changed, or with words as arguments, every input and result of those.
// Freestanding on Linux, for qemu-aarch64; with libc on macOS, for m27aot.
typedef unsigned char u8; typedef unsigned short u16; typedef unsigned int u32; typedef unsigned long long u64;
extern void (*const sweep_fn[])(void); extern const u32 sweep_word[], sweep_n;
static char buf[1 << 16]; static int bn;
#ifdef __linux__
static long sys(long n, long a, long b, long c) { register long x8 __asm__("x8") = n, x0 __asm__("x0") = a, x1 __asm__("x1") = b, x2 __asm__("x2") = c; __asm__ volatile("svc 0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2) : "memory"); return x0; }
static void flush(void) { sys(64, 1, (long)buf, bn); bn = 0; }
#else
#include <setjmp.h>
#include <signal.h>
#include <unistd.h>
static sigjmp_buf trap;
static void trapped(int s) { siglongjmp(trap, s); }
static void flush(void) { write(1, buf, bn); bn = 0; }
#endif
static void ch(char c) { buf[bn++] = c; if (bn == sizeof buf) flush(); }
static void hex(u64 v, int n) { for (int i = n - 1; i >= 0; i--) ch("0123456789abcdef"[(v >> 4 * i) & 15]); }
static void str(const char *s) { while (*s) ch(*s++); }
typedef struct { u64 d[2]; } q;
/* v with every NaN lane of this width turned into one NaN: SSE's default NaN is negative, arm64's positive */
static u64 nonan(u64 v, int bits) {
  u64 one = bits == 64 ? ~0ull : (1ull << bits) - 1, inf = bits == 16 ? 0x7c00 : bits == 32 ? 0x7f800000 : 0x7ff0000000000000, r = 0;
  for (int i = 0; i < 64; i += bits) { u64 l = v >> i & one; r |= ((l & one >> 1) > inf ? inf | 1 : l) << i; }
  return r;
}
static u64 seed = 0x9e3779b97f4a7c15ull;
static u64 rnd(void) { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; return seed; }
static u64 rep(u64 v, int bits) { if (bits == 64) return v; v &= (1ull << bits) - 1; for (; bits < 64; bits *= 2) v |= v << bits; return v; }
static const u16 h16[] = {0x8000, 0x7fff, 0x0001, 0xffff, 0x0000, 0x4000, 0xc000, 0x8001, 0x3c00, 0xbc00, 0x7c00, 0xfc00, 0x7e01, 0x7c01, 0x0400, 0x03ff, 0x7bff, 0x3800, 0x3e00, 0x4100, 0x4248, 0x5640};
static const u32 h32[] = {0x80000000, 0x7fffffff, 1, 0xffffffff, 0, 0x40000000, 0xc0000000, 0x80000001, 0x3f800000, 0xbf800000, 0x7f800000, 0xff800000, 0x7fc00001, 0x7f800001, 0x00800000, 0x007fffff, 0x7f7fffff, 0x3f000000, 0x3fc00000, 0x40200000, 0x4effffff, 0x4f000000, 0x5f000000, 0xcf000000, 0x33800000, 0x477ff000, 0x38800000, 0x00008000};
static const u64 h64[] = {0x8000000000000000, 0x7fffffffffffffff, 1, ~0ull, 0, 0x4000000000000000, 0xc000000000000000, 0x8000000000000001, 0x3ff0000000000000, 0xbff0000000000000, 0x7ff0000000000000, 0xfff0000000000000, 0x7ff8000000000001, 0x7ff0000000000001, 0x0010000000000000, 0x000fffffffffffff, 0x7fefffffffffffff, 0x3fe0000000000000, 0x3ff8000000000000, 0x4004000000000000, 0x43e0000000000000, 0xc3e0000000000000, 0x41dfffffffc00000, 0x36a0000000000000, 0x47efffffe0000000, 0x47effffff0000000, 0x00000000ffffffff, 0xffffffff80000000};
#define N(a) (int)(sizeof a / sizeof *a)
#define NIN 120
static q in[NIN][3];
static void fill(void) {
  for (int k = 0; k < NIN; k++)
    for (int r = 0; r < 3; r++)
      for (int j = 0; j < 2; j++) {
        u64 x = rnd(), v;
        if (k < 14) { static const u8 e[] = {0x80, 0x7f, 1, 0xff, 0, 0x40, 0x81}; int w = 8 << (k % 4); v = w == 8 ? rep(e[(k / 4 + r * 3 + j) % 7], 8) : w == 16 ? rep(h16[(k / 4 + r) % 4], 16) : w == 32 ? rep(h32[(k / 4 + r) % 4], 32) : h64[(k / 4 + r) % 4]; }
        else if (k < 45) v = (u64)h16[x % N(h16)] | (u64)h16[(x >> 8) % N(h16)] << 16 | (u64)h16[(x >> 16) % N(h16)] << 32 | (u64)h16[(x >> 24) % N(h16)] << 48;
        else if (k < 75) v = h32[x % N(h32)] | (u64)h32[(x >> 8) % N(h32)] << 32;
        else if (k < 95) v = h64[x % N(h64)];
        else if (k < 105) { static const u8 s[] = {0, 1, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 100, 127, 128, 129, 192, 224, 240, 248, 249, 255}; v = r == 2 ? rep(s[x % 24], 8 << (x >> 32) % 3) : x; if (r == 2 && k & 1) v &= 0x00ff00ff00ff00ffull; }
        else v = x;
        in[k][r].d[j] = v;
      }
}
static int main_(int argc, char **argv) {
  /* sN as the first argument: other random inputs */
  if (argc > 1 && argv[1][0] == 's') { for (char *p = argv[1] + 1; *p; p++) seed = seed * 31 + (u64)*p; argc--, argv++; }
  fill();
#ifndef __linux__
  static char st[65536]; stack_t ss = {.ss_sp = st, .ss_size = sizeof st}; sigaltstack(&ss, 0);
  static const int sg[] = {SIGILL, SIGTRAP, SIGSEGV, SIGBUS, SIGABRT}; for (int i = 0; i < 5; i++) { struct sigaction sa = {.sa_handler = trapped, .sa_flags = SA_ONSTACK}; sigaction(sg[i], &sa, 0); }
#endif
  for (u32 i = 0; i < sweep_n; i++) {
    u32 w = sweep_word[i];
    int show = argc < 2;
    for (int a = 1; a < argc; a++) { u32 v = 0; for (char *p = argv[a]; *p; p++) v = v * 16 + (u32)(*p <= '9' ? *p - '0' : *p - 'a' + 10); if (v == w) show = 2; }
    if (!show) continue;
    u64 h = 0xcbf29ce484222325ull, hn[3] = {h, h, h};
#ifndef __linux__
    volatile int sgn = sigsetjmp(trap, 1); if (sgn) { hex(w, 8); str(" trap"); hex((u64)sgn, 2); ch('\n'); continue; }
#endif
    for (int k = 0; k < NIN; k++) {
      static u8 mem[96] __attribute__((aligned(16))); static struct { q v[4]; u64 x1, x2, nzcv; u8 m[96]; } o; q *p = in[k]; void (*f)(void) = sweep_fn[i];
      for (int j = 0; j < 96; j++) mem[j] = ((u8 *)p)[j % 48] ^ (u8)(j / 48);
      int ptr = (w >> 24 & 0xbf) == 0x0c || (w >> 24 & 0xbf) == 0x0d || (w >> 25 & 5) == 4;
      register u64 a1 __asm__("x1") = p[0].d[0], a2 __asm__("x2") = ptr ? (u64)mem : p[1].d[0], a3 __asm__("x3") = 24, a4 __asm__("x4") = 40;
      u64 fl, sr;
      __asm__ volatile(
          "msr fpsr, xzr\n ldp q1, q2, [%4]\n ldr q3, [%4, #32]\n ldr q4, [%4, #8]\n clrex\n msr nzcv, %9\n blr %6\n"
          "mrs %2, nzcv\n mrs %3, fpsr\n stp q1, q2, [%5]\n stp q3, q4, [%5, #32]"
          : "+r"(a1), "+r"(a2), "=&r"(fl), "=&r"(sr)
          : "r"(p), "r"(o.v), "r"(f), "r"(a3), "r"(a4), "r"(p[2].d[1] << 28)
          : "x30", "memory", "cc", "x0", "x5", "x6", "x7", "x8", "x9", "x10", "x11", "x12", "x13", "x14", "x15", "x16", "x17",
            "v0", "v1", "v2", "v3", "v4", "v5", "v6", "v7", "v16", "v17", "v18", "v19", "v20", "v21", "v22", "v23", "v24", "v25",
            "v26", "v27", "v28", "v29", "v30", "v31");
      o.x1 = a1; o.x2 = ptr ? a2 - (u64)mem : a2; o.nzcv = fl | (sr >> 27 & 1); /* and QC */
      for (int j = 0; j < 96; j++) o.m[j] = mem[j];
      if (show == 2) { hex(p[0].d[0], 16); ch(' '); hex(p[1].d[1], 16); hex(p[1].d[0], 16); str(" -> "); for (int r = 0; r < 4; r++) { hex(o.v[r].d[1], 16); hex(o.v[r].d[0], 16); ch(' '); } hex(o.x1, 16); ch(' '); hex(o.x2, 16); ch(' '); hex(o.nzcv, 8); ch('\n'); }
      for (u32 b = 0; b < sizeof o; b++) { h ^= ((u8 *)&o)[b]; h *= 0x100000001b3ull; }
      for (int n = 0; n < 3; n++) for (u32 b = 0; b < sizeof o / 8; b++) { hn[n] ^= nonan(((u64 *)&o)[b], 16 << n); hn[n] = (hn[n] ^ hn[n] >> 29) * 0x100000001b3ull; }
    }
    if (show == 1) { hex(w, 8); ch(' '); hex(h, 16); for (int n = 0; n < 3; n++) { ch(' '); hex(hn[n], 16); } ch('\n'); }
  }
  flush();
  return 0;
}
#ifdef __linux__
__asm__(".globl _start\n_start: ldr x0, [sp]\n add x1, sp, #8\n and sp, x1, #-16\n b start_c\n");
__attribute__((used)) void start_c(int c, char **v) { main_(c, v); sys(94, 0, 0, 0); }
#else
int main(int c, char **v) { return main_(c, v); }
#endif
