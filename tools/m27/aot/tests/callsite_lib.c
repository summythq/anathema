// The x86_64 side of tests/callsite_test.c: functions no table of m27aot knows, shaped like CoreUtils' NSErrorV and
// LaunchServices' _LSGetVersionFromString.
#include <stdarg.h>
#include <stdio.h>
typedef struct { long a, b, c, d; } big;
typedef struct { double m[16]; } mat;
int cs_errorV(char *out, long code, const char *fmt, va_list ap) {
  int n = sprintf(out, "%ld: ", code);
  return n + vsnprintf(out + n, 200, fmt, ap);
}
big cs_version(const char *s, long k) { return (big){s[0], s[1], k, -k}; }
mat cs_matrix(double x, int n) { mat m; for (int i = 0; i < 16; i++) m.m[i] = x * i + n; return m; }
big cs_bothV(long k, const char *fmt, va_list ap) { big r = {k, va_arg(ap, int), 0, 0}; r.c = (long)va_arg(ap, double); r.d = fmt[0]; return r; }
const char *cs_keep(const char *s) { return s; }
// returns nothing in memory; its second argument is the address of a named argument its caller got on the stack
long cs_first(const char *what, const long *p) { return p[0]; }
