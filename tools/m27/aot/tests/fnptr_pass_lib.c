// The library of fnptr_pass_test.c: it names neither function it is handed
#include <setjmp.h>
#include <stddef.h>
void format(int (*f)(char *, size_t, const char *, ...), char *b, size_t n) { f(b, n, "%d %s %g", 3, "abc", 2.5); }
void leave(void (*f)(jmp_buf, int), jmp_buf j) { volatile char big[65536]; big[0] = 1; f(j, 5); }
