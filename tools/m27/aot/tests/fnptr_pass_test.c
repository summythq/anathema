// Build: clang -target arm64-apple-macos14 -O1 -dynamiclib tests/fnptr_pass_lib.c -install_name @rpath/libfp.dylib -o libfp.dylib
//        clang -target arm64-apple-macos14 -O1 tests/fnptr_pass_test.c libfp.dylib -Wl,-rpath,@executable_path -o fp
// Recompile both, run: tests/fnptr_pass_test.expected. snprintf and longjmp handed to another recompiled image.
#include <setjmp.h>
#include <stdio.h>
void format(int (*f)(char *, size_t, const char *, ...), char *b, size_t n);
void leave(void (*f)(jmp_buf, int), jmp_buf j);
int main(void) {
  char b[64]; format(snprintf, b, sizeof b); puts(b);
  jmp_buf j; int r = setjmp(j); if (!r) leave(longjmp, j); printf("longjmp %d\n", r);
  // the library's arm stack goes back too: 64 KB of it a time, 1000 times
  volatile int n = 0; for (int i = 0; i < 1000; i++) if (!setjmp(j)) leave(longjmp, j); else n++;
  printf("%d times\n", n);
}
