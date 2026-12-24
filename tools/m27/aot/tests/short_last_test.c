// Build: clang -target arm64-apple-macos14 -O1 -dynamiclib tests/short_last_lib.c -install_name @rpath/libsl.dylib -o libsl.dylib, link the program
// with it, recompile both, run: tests/short_last_test.expected
// A last function of __text shorter than a stub was taken for the stub after it: a struct-return call of it made every
// call of that import one, and the import got its arguments shifted by one.
#include <stdio.h>
int f(int, const char *, const char *);
int main(void) { printf("%d %d %d\n", f(3, "abcde", "abcdz"), f(4, "abcde", "abcdz"), f(4, "abcdz", "abcde")); }
