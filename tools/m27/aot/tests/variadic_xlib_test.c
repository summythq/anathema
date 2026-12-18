// Variadic calls into another translated image (tests/variadic_xlib_lib.c): see there.
// Build: clang -target arm64-apple-macos14 -O1 tests/variadic_xlib_test.c -L. -lvxlib -Wl,-rpath,@executable_path
//   -o variadic_xlib_test (on Linux add -isysroot <MacOSX.sdk> -fuse-ld=lld); translate both, the library next to the
//   program. The output has to match variadic_xlib_test.expected.
#include <stdio.h>
#include <stdlib.h>

int sqlite3_config(int op, ...);
void sqlite3_log(int code, const char *fmt, ...);
int sqlite3_db_config(void *db, int op, ...);
char *sqlite3_mprintf(const char *fmt, ...);
char *apr_psprintf(void *pool, const char *fmt, ...);

static int calls;
static void on_log(void *arg, int code, const char *msg) {
  calls++;
  printf("log [%s] code %d msg [%s]\n", (const char *)arg, code, msg);
}

int main(void) {
  printf("1 %d\n", sqlite3_config(16, on_log, (void *)"the log argument"));
  sqlite3_log(7, "%s %d %s", "first", 2, "message");
  sqlite3_log(28, "statement aborts at %d: [%s]", 9, "PRAGMA journal_mode=WAL");
  printf("2 calls %d\n", calls);
  int out = 0;
  sqlite3_db_config((void *)3, 1000, 1, 2, 3, 4, &out);
  printf("3 %d\n", out);
  char *s = sqlite3_mprintf("%s-%d-%s", "a", 5, "b");
  printf("4 [%s]\n", s);
  free(s);
  s = apr_psprintf(NULL, "%s %d %.2f %c", "x", 3, 2.5, '!');
  printf("5 [%s]\n", s);
  free(s);
  return 0;
}
