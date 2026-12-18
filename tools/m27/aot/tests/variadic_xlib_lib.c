// The library side of tests/variadic_xlib_test.c: variadic functions of a library the program brings with it, both
// translated. The names are ones m27aot's variadic tables know (SQLite's and APR's), so the program's calls to them get
// a variadic bridge, which moves the arm64 stack slots into x86_64 registers: right for an x86 callee, wrong for this
// one, which is arm code and reads its variadic part from the arm stack (Audacity: sqlite3_config(SQLITE_CONFIG_LOG,
// fn, arg) stored a stale stack word as the log callback, and the first sqlite3_log called it).
// Build: clang -target arm64-apple-macos14 -O1 -dynamiclib tests/variadic_xlib_lib.c -install_name @rpath/libvxlib.dylib
//   -o libvxlib.dylib (on Linux add -isysroot <MacOSX.sdk> -fuse-ld=lld)
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef void (*log_fn)(void *, int, const char *);
static log_fn g_log;
static void *g_arg;
static int g_dbflags[4];

int sqlite3_config(int op, ...) {
  va_list ap;
  va_start(ap, op);
  if (op == 16) { // SQLITE_CONFIG_LOG
    g_log = va_arg(ap, log_fn);
    g_arg = va_arg(ap, void *);
  }
  va_end(ap);
  return 0;
}

void sqlite3_log(int code, const char *fmt, ...) {
  char buf[256];
  va_list ap;
  va_start(ap, fmt);
  vsnprintf(buf, sizeof buf, fmt, ap);
  va_end(ap);
  if (g_log)
    g_log(g_arg, code, buf);
}

// (db, op, four ints, a pointer): more variadic words than registers would hold after the fixed ones
int sqlite3_db_config(void *db, int op, ...) {
  va_list ap;
  va_start(ap, op);
  for (int i = 0; i < 4; i++)
    g_dbflags[i] = va_arg(ap, int);
  int *out = va_arg(ap, int *);
  va_end(ap);
  *out = (int)(long)db + op + g_dbflags[0] + g_dbflags[1] * 10 + g_dbflags[2] * 100 + g_dbflags[3] * 1000;
  return 0;
}

char *sqlite3_mprintf(const char *fmt, ...) {
  va_list ap;
  va_start(ap, fmt);
  char *s = NULL;
  vasprintf(&s, fmt, ap);
  va_end(ap);
  return s;
}

// a printf-style one (the format bridge): APR's
char *apr_psprintf(void *pool, const char *fmt, ...) {
  (void)pool;
  va_list ap;
  va_start(ap, fmt);
  char *s = NULL;
  vasprintf(&s, fmt, ap);
  va_end(ap);
  return s;
}
