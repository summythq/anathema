// Calls to x86_64 functions that m27aot has no table entry for, where the call itself shows what is needed
// (src/callsites.rs): a va_list, and a struct returned through x8. Before, the first died in vsnprintf like rapportd in
// NSErrorV, the second in the callee like icdd in _LSGetVersionFromString.
// Build the library for each side and the program for arm64 (Linux: add -isysroot $SDK -fuse-ld=lld):
//   clang -target x86_64-apple-macos14 -dynamiclib -O1 tests/callsite_lib.c -install_name @rpath/libcs.dylib -o x86/libcs.dylib
//   clang -target arm64-apple-macos14 -dynamiclib -O1 tests/callsite_lib.c -install_name @rpath/libcs.dylib -o arm/libcs.dylib
//   clang -target arm64-apple-macos14 -O2 tests/callsite_test.c -Larm -lcs -Wl,-rpath,@executable_path -o cst
// Run:  m27aot cst -o cst.x86 --work w;  beside x86/libcs.dylib, ./cst.x86 must end in "all ok". So must a run beside the
// arm64 library recompiled with m27aot: there both sides keep the arm64 convention.
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
typedef struct { long a, b, c, d; } big;
typedef struct { double m[16]; } mat;
int cs_errorV(char *out, long code, const char *fmt, va_list ap);
big cs_version(const char *s, long k);
mat cs_matrix(double x, int n);
big cs_bothV(long k, const char *fmt, va_list ap);
const char *cs_keep(const char *s);
long cs_first(const char *what, const long *p);

static int bad;
static void ok(const char *what, int good) { printf("%-12s %s\n", what, good ? "ok" : "WRONG"); fflush(stdout); bad |= !good; }

// the way an NSError category or a logger wraps its V function
__attribute__((noinline)) static int errorf(char *out, long code, const char *fmt, ...) {
  va_list ap;
  va_start(ap, fmt);
  int n = cs_errorV(out, code, fmt, ap);
  va_end(ap);
  return n;
}
// work before the call, so the va_list waits in the frame
__attribute__((noinline)) static int errorf2(char *out, long code, const char *fmt, ...) {
  va_list ap;
  va_start(ap, fmt);
  const char *f = cs_keep(fmt);
  if (code > 5) f = cs_keep(f + 1);
  int n = cs_errorV(out, code, f, ap);
  va_end(ap);
  return n;
}
__attribute__((noinline)) static big both(long k, const char *fmt, ...) {
  va_list ap;
  va_start(ap, fmt);
  big r = cs_bothV(k, fmt, ap);
  va_end(ap);
  return r;
}
// the result address comes in x8 and goes on in x8, in a tail call
__attribute__((noinline)) static big wrapper(const char *s) { return cs_version(cs_keep(s), 9); }
// x8 set in one block, the call in another
__attribute__((noinline)) static void into(big *out, const char *s, int flag) {
  if (flag) s = cs_keep("zz");
  *out = cs_version(s, flag);
}
// ten named arguments: the address of the ninth is the stack pointer at entry, and it is not a va_list
__attribute__((noinline)) static long named(long a, long b, long c, long d, long e, long f, long g, long h, long i, long j) {
  return cs_first("x", &i) + a + b + c + d + e + f + g + h + j;
}

int main(void) {
  char b[256];
  errorf(b, 7, "%s %d %.2f %c", "str", 42, 2.5, 'x');
  ok("va_list", !strcmp(b, "7: str 42 2.50 x"));
  errorf2(b, 8, "!%d %s", -3, "later");
  ok("va_list 2", !strcmp(b, "8: -3 later"));
  big r = cs_version("AB", 5);
  ok("struct", r.a == 'A' && r.b == 'B' && r.c == 5 && r.d == -5);
  mat m = cs_matrix(1.5, 3);
  ok("matrix", m.m[0] == 3 && m.m[15] == 25.5);
  r = wrapper("CD");
  ok("tail call", r.a == 'C' && r.b == 'D' && r.c == 9 && r.d == -9);
  into(&r, "EF", 0);
  ok("blocks", r.a == 'E' && r.b == 'F' && r.c == 0);
  into(&r, "EF", 1);
  ok("blocks 2", r.a == 'z' && r.b == 'z' && r.c == 1);
  r = both(3, "q", 11, 12.0);
  ok("both", r.a == 3 && r.b == 11 && r.c == 12 && r.d == 'q');
  ok("stack arg", named(1, 1, 1, 1, 1, 1, 1, 1, 100, 1) == 109);
  puts(bad ? "FAILED" : "all ok");
  return bad;
}
