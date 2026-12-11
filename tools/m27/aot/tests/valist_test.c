#include <stdio.h>
#include <stdarg.h>
#include <string.h>
#include <stdlib.h>
#include <CoreFoundation/CoreFoundation.h>
__attribute__((noinline)) static int fmt(char *b, size_t n, const char *f, ...) { va_list ap; va_start(ap, f); int r = vsnprintf(b, n, f, ap); va_end(ap); return r; }
__attribute__((noinline)) static char *afmt(const char *f, ...) { va_list ap; va_start(ap, f); char *s = 0; vasprintf(&s, f, ap); va_end(ap); return s; }
__attribute__((noinline)) static void pf(const char *f, ...) { va_list ap; va_start(ap, f); vfprintf(stdout, f, ap); va_end(ap); }
__attribute__((noinline)) static CFStringRef cff(CFStringRef f, ...) { va_list ap; va_start(ap, f); CFStringRef s = CFStringCreateWithFormatAndArguments(0, 0, f, ap); va_end(ap); return s; }
int main(int argc, char **argv) {
  char b[256];
  int r = fmt(b, sizeof b, "%2u ch, %6.0f Hz, %s (0x%08X) ", 2u, 48000.0 + argc, "lpcm", 0xEu);
  printf("[%s] %d\n", b, r);
  r = snprintf(b, sizeof b, "%2u ch, %6.0f Hz, %s (0x%08X) ", 2u, 48000.0, "lpcm", 0xEu);
  printf("[%s] %d\n", b, r);
  char *s = afmt("%lld %.3f %c %s %p", -5ll, 3.14159, 'x', "str", (void *)0x1234);
  printf("[%s]\n", s); free(s);
  pf("%d %d %f %f %d %d %d %d %d %d %f\n", 1, 2, 3.0, 4.0, 5, 6, 7, 8, 9, 10, 11.0);
  CFStringRef cs = cff(CFSTR("%@ %d %.1f"), CFSTR("obj"), 42, 2.5);
  CFStringGetCString(cs, b, sizeof b, kCFStringEncodingUTF8); printf("[%s]\n", b);
  return 0;
}
