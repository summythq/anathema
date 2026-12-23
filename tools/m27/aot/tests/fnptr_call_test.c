// Build: clang -target arm64-apple-macos14 -w -O1 tests/fnptr_call_test.c -o fc; recompile, run: tests/fnptr_call_test.expected
// C functions whose arguments or results differ between arm64 and x86_64 beyond the registers, called through a pointer:
// one the program was linked with (libpng keeps longjmp's this way, loggers printf's) and one from dlsym.
#include <CoreFoundation/CoreFoundation.h>
#include <dlfcn.h>
#include <fcntl.h>
#include <setjmp.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
static int (*vp)(const char *, va_list) = vprintf;
static int (*pf)(const char *, ...) = printf;
static int (*vs)(char *, size_t, const char *, va_list) = vsnprintf;
static int (*sc)(const char *, const char *, ...) = sscanf;
static int (*fc)(int, int, ...) = fcntl;
static Boolean (*eq)(CFTypeRef, CFTypeRef) = CFEqual;
static void (*lj)(jmp_buf, int) = longjmp;
__attribute__((constructor)) static void keep(void) { __asm__ volatile("" : : "r"(&vp), "r"(&pf), "r"(&vs), "r"(&sc), "r"(&fc), "r"(&eq), "r"(&lj) : "memory"); }
__attribute__((noinline)) static void say(const char *f, ...) { va_list a; va_start(a, f); vp(f, a); va_end(a); }
__attribute__((noinline)) static void format(char *b, size_t n, const char *f, ...) { va_list a; va_start(a, f); vs(b, n, f, a); va_end(a); puts(b); }
__attribute__((noinline)) static void leave(jmp_buf j) { lj(j, 7); }
int main(void) {
  setvbuf(stdout, 0, _IONBF, 0);
  char b[100]; int x = 0, y = 0; jmp_buf j; struct stat s;
  pf("printf %d %s %g\n", 3, "abc", 2.5);
  sc("12 34", "%d %d", &x, &y); printf("sscanf %d %d\n", x, y);
  say("vprintf %d %s %g\n", 3, "abc", 2.5); format(b, sizeof b, "vsnprintf %d %s %g", 3, "abc", 2.5);
  int fd = fc(1, F_DUPFD, 57); printf("fcntl %d\n", fd); close(fd);
  printf("CFEqual %d %d\n", eq(CFSTR("a"), CFSTR("a")), eq(CFSTR("a"), CFSTR("b")));
  x = setjmp(j); if (!x) leave(j); printf("longjmp %d\n", x);
  int (*dp)(const char *, ...) = (int (*)(const char *, ...))dlsym(RTLD_DEFAULT, "printf"); dp("dlsym printf %d %s %g\n", 3, "abc", 2.5);
  int (*op)(const char *, int, ...) = (int (*)(const char *, int, ...))dlsym(RTLD_DEFAULT, "open"); strcpy(b, "/tmp/m27aot-fnptr-XXXXXX"); mktemp(b);
  int (*st)(const char *, struct stat *) = (int (*)(const char *, struct stat *))dlsym(RTLD_DEFAULT, "stat");
  umask(0); fd = op(b, O_CREAT | O_RDWR | O_EXCL, 0640); write(fd, "12345", 5); close(fd);
  memset(&s, 0, sizeof s); x = st(b, &s); unlink(b); printf("dlsym open and stat %d: mode %o size %lld links %d\n", x, s.st_mode, s.st_size, s.st_nlink);
}
