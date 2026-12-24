// The library of short_last.c: s, one branch to g, is the last function, and strncasecmp's stub, the only one, comes right after.
#include <strings.h>
typedef struct { long a[5]; } big;
__attribute__((noinline)) big g(int x) { big b = {{x, x + 1, x + 2, x + 3, x + 4}}; __asm__ volatile("" : : "r"(&b) : "memory"); return b; }
__attribute__((noinline)) static big s(int x);
int f(int x, const char *p, const char *q) { big b = s(x); int r = strncasecmp(p, q, b.a[1]); return (r > 0) - (r < 0) + (int)b.a[4] * 10; }
__attribute__((noinline)) static big s(int x) { return g(x); }
