// difftest: flags=-O1
// Integer edges: division, shifts, bitfields, carries, saturation, conversions out of range, counting, crc32, multiply-high.
#include <arm_acle.h>
#include <arm_neon.h>
#include <limits.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#pragma clang fp exceptions(ignore)
#define N __attribute__((noinline)) static
static const int64_t V[] = {0, 1, -1, 2, 7, 31, 32, 63, 64, 127, 128, 255, 256, 32767, 32768, 65535, INT_MAX, INT_MIN, UINT_MAX, 1L << 32, INT64_MAX, INT64_MIN, 0x123456789abcdef0, 0x8000000080000000};
static const double F[] = {0.0, -0.0, 0.5, -0.5, 1.5, 2.5, -2.5, 0.49999999999999994, 2147483647.5, -2147483648.5, 4294967295.5, 9.2233720368547758e18, -9.3e18, 1.9e19, 1e300, -1e300, INFINITY, -INFINITY, NAN, 1e-310, 5e-324, 16777217.0, 0x1.fffffffffffffp1023};
// a hash per place in the source (its __COUNTER__), so that a difference names the instruction
static uint64_t hs[400]; static void hh(int k, uint64_t v) { hs[k] = (hs[k] ^ v) * 1099511628211u; hs[k] ^= hs[k] >> 29; }
#define H(v) hh(__COUNTER__, v)
static void P(const char *n) { printf("%s", n); for (int k = 0; k < 400; k++) if (hs[k]) printf(" %d:%08x", k, (unsigned)(hs[k] ^ hs[k] >> 32)); puts(""); memset(hs, 0, sizeof hs); }
static uint64_t db(double d) { union { double d; uint64_t u; } x = {d}; return d != d ? 1 : x.u; }
N void divs(int64_t a, int64_t b) { H(__builtin_choose_expr(1, ({ int64_t q; __asm__("sdiv %0, %1, %2" : "=r"(q) : "r"(a), "r"(b)); q; }), 0)); H(({ uint64_t q; __asm__("udiv %0, %1, %2" : "=r"(q) : "r"(a), "r"(b)); q; })); H(({ uint32_t q; __asm__("sdiv %w0, %w1, %w2" : "=r"(q) : "r"(a), "r"(b)); q; })); H(({ uint32_t q; __asm__("udiv %w0, %w1, %w2" : "=r"(q) : "r"(a), "r"(b)); q; })); }
#define OP2(o, w) { uint64_t r; __asm__(#o " %" #w "0, %" #w "1, %" #w "2" : "=r"(r) : "r"(a), "r"(b)); H(r); }
N void shifts(int64_t a, int64_t b) { OP2(lsl, w) OP2(lsl, x) OP2(lsr, w) OP2(lsr, x) OP2(asr, w) OP2(asr, x) OP2(ror, w) OP2(ror, x) OP2(bic, x) OP2(eon, w) OP2(orn, x) OP2(smulh, x) OP2(umulh, x) OP2(mul, w) }
#define FL(o, w) { uint64_t r, f; __asm__(#o " %" #w "0, %" #w "2, %" #w "3\n mrs %1, nzcv" : "=&r"(r), "=r"(f) : "r"(a), "r"(b) : "cc"); H(r); H(f); }
#define FC(o, w, c) { uint64_t r, f; __asm__("cmp %x4, #" #c "\n" #o " %" #w "0, %" #w "2, %" #w "3\n mrs %1, nzcv" : "=&r"(r), "=r"(f) : "r"(a), "r"(b), "r"(a ^ b) : "cc"); H(r); H(f); }
N void flags(int64_t a, int64_t b) { FL(adds, w) FL(adds, x) FL(subs, w) FL(subs, x) FL(ands, w) FL(ands, x) FL(bics, w) FL(bics, x) FC(adcs, w, 0) FC(adcs, x, 1) FC(sbcs, w, 1) FC(sbcs, x, 0) FC(adc, x, 5) FC(sbc, w, 5) }
#define EX(e, s) { uint64_t r, f; __asm__("adds %0, %2, %w3, " #e " #" #s "\n mrs %1, nzcv" : "=&r"(r), "=r"(f) : "r"(a), "r"(b) : "cc"); H(r); H(f); __asm__("sub %0, %1, %w2, " #e " #" #s : "=r"(r) : "r"(a), "r"(b)); H(r); }
N void ext(int64_t a, int64_t b) { EX(uxtb, 0) EX(uxth, 1) EX(uxtw, 2) EX(sxtb, 3) EX(sxth, 4) EX(sxtw, 0) }
#define CC(c) { uint64_t r; __asm__("cmp %w1, %w2\n csel %0, %1, %2, " #c "\n csinc %0, %0, %2, " #c : "=&r"(r) : "r"(a), "r"(b) : "cc"); H(r); __asm__("cmp %1, %2\n csneg %0, %1, %2, " #c "\n ccmp %0, #7, #9, " #c "\n csetm %w0, " #c "\n cinv %0, %0, vs" : "=&r"(r) : "r"(a), "r"(b) : "cc"); H(r); }
N void conds(int64_t a, int64_t b) { CC(eq) CC(ne) CC(hs) CC(lo) CC(mi) CC(pl) CC(vs) CC(vc) CC(hi) CC(ls) CC(ge) CC(lt) CC(gt) CC(le) }
#define U1(o, w) { uint64_t r = 0; __asm__(#o " %" #w "0, %" #w "1" : "=r"(r) : "r"(a)); H(r); }
#define BF(o, w, l, n) { uint64_t r = ~a * 3; __asm__(#o " %" #w "0, %" #w "1, #" #l ", #" #n : "+r"(r) : "r"(a)); H(r); }
N void ones(int64_t a) { U1(clz, w) U1(clz, x) U1(cls, w) U1(cls, x) U1(rbit, w) U1(rbit, x) U1(rev, w) U1(rev, x) U1(rev16, w) U1(rev16, x) U1(rev32, x) BF(bfi, w, 3, 7) BF(bfi, x, 40, 24) BF(bfxil, w, 5, 27) BF(bfxil, x, 0, 64) BF(ubfx, x, 33, 9) BF(sbfx, w, 31, 1) BF(sbfiz, x, 62, 2) BF(ubfiz, w, 8, 24) BF(sbfx, x, 7, 57)
  uint32_t c = (uint32_t)a; H(__crc32b(c, a)); H(__crc32h(c, a)); H(__crc32w(c, a >> 9)); H(__crc32d(c, a)); H(__crc32cb(c, a)); H(__crc32ch(c, a)); H(__crc32cw(c, a)); H(__crc32cd(c, a)); }
#define FI(o, w, t) { uint64_t r; __asm__(#o " %" #w "0, %" #t "1" : "=r"(r) : "w"(d)); H(r); }
#define ALL(o) FI(o##s, w, d) FI(o##s, x, d) FI(o##u, w, d) FI(o##u, x, d)
N void conv(double d) { ALL(fcvtz) ALL(fcvtn) ALL(fcvta) ALL(fcvtm) ALL(fcvtp) FI(fjcvtzs, w, d) float f = (float)d; H(f != f ? 2 : vreinterpret_u32_f32(vdup_n_f32(f))[0]); { uint64_t r; __asm__("fcvtzs %0, %s1, #7\n" : "=r"(r) : "w"(f)); H(r); __asm__("fcvtzu %w0, %d1, #31\n" : "=r"(r) : "w"(d)); H(r); } __fp16 q = (__fp16)d; H(db(q)); { double r; 
#define FR(o) __asm__(#o " %d0, %d1" : "=w"(r) : "w"(d)); H(db(r)); __asm__(#o " %s0, %s1" : "=w"(r) : "w"(f)); H(db((float)vget_lane_f32(vreinterpret_f32_f64(vdup_n_f64(r)), 0)));
  FR(frintn) FR(frinta) FR(frintm) FR(frintp) FR(frintz) FR(frinti) FR(frintx) FR(fsqrt) FR(fabs) FR(fneg) FR(frecpe) FR(frsqrte) FR(frecpx) } }
#define F2(o) { double r; __asm__(#o " %d0, %d1, %d2" : "=w"(r) : "w"(a), "w"(b)); H(db(r)); float x = a, y = b, z; __asm__(#o " %s0, %s1, %s2" : "=w"(z) : "w"(x), "w"(y)); H(db(z)); }
N void fp2(double a, double b) { F2(fadd) F2(fsub) F2(fmul) F2(fdiv) F2(fnmul) F2(fmax) F2(fmin) F2(fmaxnm) F2(fminnm) F2(fabd) F2(fmulx) F2(frecps) F2(frsqrts) uint64_t f; __asm__("fcmp %d1, %d2\n mrs %0, nzcv" : "=r"(f) : "w"(a), "w"(b) : "cc"); H(f); __asm__("fcmp %d1, %d2\n fccmpe %d2, %d1, #6, le\n mrs %0, nzcv" : "=r"(f) : "w"(a), "w"(b) : "cc"); H(f); H((a < b) | (a <= b) << 1 | (a > b) << 2 | (a >= b) << 3 | (a == b) << 4 | (a != b) << 5 | !(a < b) << 6 | !(a > b) << 7); }
N void fp3(double a, double b, double c) { double r; 
#define F3(o) __asm__(#o " %d0, %d1, %d2, %d3" : "=w"(r) : "w"(a), "w"(b), "w"(c)); H(db(r)); { float x = a, y = b, z = c, w; __asm__(#o " %s0, %s1, %s2, %s3" : "=w"(w) : "w"(x), "w"(y), "w"(z)); H(db(w)); }
  F3(fmadd) F3(fmsub) F3(fnmadd) F3(fnmsub) }
N void wide(__int128 a, __int128 b) { __int128 r = a * b; H(r); H(r >> 64); if (b) { r = a / b; H(r); H(r >> 64); r = a % b; H(r); r = (unsigned __int128)a / b; H(r); H(r >> 64); } r = a << (b & 127); H(r); H(r >> 64); r = a >> (b & 127); H(r); H(r >> 64); H(a < b); double d = a; H(db(d)); H(db((unsigned __int128)a)); }
N void itof(int64_t a) { H(db(a)); H(db((uint64_t)a)); H(db((float)a)); H(db((float)(uint64_t)a)); H(db((int)a)); H(db((unsigned)a)); H(db((float)(int)a)); double r; __asm__("scvtf %d0, %1, #12" : "=w"(r) : "r"(a)); H(db(r)); __asm__("ucvtf %d0, %w1, #3" : "=w"(r) : "r"(a)); H(db(r)); }
int main(void) {
  int n = sizeof V / 8, m = sizeof F / 8;
#define E2(f) for (int i = 0; i < n; i++) for (int j = 0; j < n; j++) f(V[i], V[j]); P(#f);
  E2(divs) E2(shifts) E2(flags) E2(ext) E2(conds) E2(wide)
  for (int i = 0; i < n; i++) ones(V[i]); P("ones"); for (int i = 0; i < n; i++) itof(V[i]); P("itof");
  for (int i = 0; i < m; i++) { conv(F[i]); char b[20]; snprintf(b, 20, "conv %d", i); P(b); }
  for (int i = 0; i < m; i++) { for (int j = 0; j < m; j++) fp2(F[i], F[j]); char b[20]; snprintf(b, 20, "fp2 %d", i); P(b); }
  for (int i = 0; i < m; i++) { for (int j = 0; j < m; j++) for (int k = 0; k < m; k++) fp3(F[i], F[j], F[k]); char b[20]; snprintf(b, 20, "fp3 %d", i); P(b); }
}
