// libplatform's private printf family takes a va_list (launchd formats every log line with _simple_vsnprintf): the
// arm64 va_list is a pointer to the stack slots and must reach the x86 callee as an x86 va_list. The translated
// binary must print what the arm64 one does. Build:
// clang -arch arm64e -O2 tests/simple_valist_test.c -o /tmp/svt; m27aot /tmp/svt -o /tmp/svt.x86 --work /tmp/svt.work
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

typedef struct _SIMPLE *_SIMPLE_STRING;
extern _SIMPLE_STRING _simple_salloc(void);
extern const char *_simple_string(_SIMPLE_STRING);
extern void _simple_sfree(_SIMPLE_STRING);
extern int _simple_vsnprintf(char *, size_t, const char *, va_list);
extern int _simple_vsprintf(_SIMPLE_STRING, const char *, va_list);
extern int _simple_vdprintf(int, const char *, va_list);

__attribute__((noinline)) static int sn(char *b, size_t n, const char *f, ...) {
  va_list ap; va_start(ap, f); int r = _simple_vsnprintf(b, n, f, ap); va_end(ap); return r;
}
__attribute__((noinline)) static void sp(_SIMPLE_STRING s, const char *f, ...) {
  va_list ap; va_start(ap, f); _simple_vsprintf(s, f, ap); va_end(ap);
}
__attribute__((noinline)) static void dp(int fd, const char *f, ...) {
  va_list ap; va_start(ap, f); _simple_vdprintf(fd, f, ap); va_end(ap);
}

int main(int argc, char **argv) {
  char b[256], ts[64];
  // the shape launchd's logger uses: a formatted timestamp passed on as a %s argument
  snprintf(ts, sizeof ts, "%04d-%02d-%02d %02d:%02d:%02d.%06d", 2026, 12, 11, 10, 9, 8, 123456 + argc);
  int r = sn(b, sizeof b, "%s (%s) <%s>: %s\n", ts, "launchd", "Notice", "hello world");
  printf("[%s] %d\n", b, r);
  r = sn(b, sizeof b, "%d %u %x %c %p %s %lld", -7, 8u, 0xbeefu, 'z', (void *)0x1234, "str", -5ll);
  printf("[%s] %d\n", b, r);
  r = sn(b, 12, "%s|%s|%s", "abcdef", "ghijkl", "mnop"); // truncated
  printf("[%s] %d\n", b, r);
  _SIMPLE_STRING s = _simple_salloc();
  sp(s, "%s-%d-%s", "x", 42, "y");
  printf("[%s]\n", _simple_string(s));
  _simple_sfree(s);
  fflush(stdout);
  dp(1, "fd %s %d\n", "write", 99);
  return 0;
}
