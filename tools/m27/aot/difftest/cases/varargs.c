// difftest: flags=-O2
// Variadics: own functions, va_copy, va_lists handed to libc, the system's variadic calls, positional formats, scanf.
#include <err.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/ipc.h>
#include <sys/sem.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#include <wchar.h>
#define N __attribute__((noinline))
struct s3 { long a, b, c; }; struct s2 { double x, y; }; struct s1 { char c[5]; };
N static double mix(int n, const char *f, ...) { va_list a, b; va_start(a, f); va_copy(b, a); double r = 0; for (int pass = 0; pass < 2; pass++) { va_list *p = pass ? &b : &a; for (const char *c = f; *c; c++) switch (*c) { case 'i': r += va_arg(*p, int); break; case 'l': r += va_arg(*p, long); break; case 'd': r += va_arg(*p, double); break; case 's': r += strlen(va_arg(*p, char *)); break; case '3': { struct s3 s = va_arg(*p, struct s3); r += s.a + s.b * 10 + s.c * 100; break; } case '2': { struct s2 s = va_arg(*p, struct s2); r += s.x - s.y; break; } case '1': { struct s1 s = va_arg(*p, struct s1); r += s.c[0] + s.c[4]; break; } case 'q': r += (double)(va_arg(*p, __int128) >> 60); break; case 'L': r += va_arg(*p, long double); break; } } va_end(a); va_end(b); return r + n; }
N static int fmt(char *b, size_t n, const char *f, ...) { va_list a, c; va_start(a, f); va_copy(c, a); int k = vsnprintf(b, n, f, a); char *q; vasprintf(&q, f, c); if (strncmp(q, b, n - 1)) puts("vasprintf differs"); free(q); va_end(a); va_end(c); return k; }
N static int two(char *b, const char *f, ...) { va_list a; va_start(a, f); int k = vsprintf(b, "%d-%s|", a); (void)f; k += vsprintf(b + k, "%.1f+%c", a); va_end(a); return k; }
N static int sc(const char *s, const char *f, ...) { va_list a; va_start(a, f); int r = vsscanf(s, f, a); va_end(a); return r; }
int main(int argc, char **argv) {
  setvbuf(stdout, 0, _IOLBF, 0);
  printf("%.3f\n", mix(1, "ildsiiiiiiid32", -1, 1L << 33, 2.5, "four", 1, 2, 3, 4, 5, 6, 7, 1.25, (struct s3){1, 2, 3}, (struct s2){9, 4}));
  printf("%.3f\n", mix(1, "1qL1i", (struct s1){"abcd"}, (__int128)5 << 70, 1.5L, (struct s1){"wxyz"}, 3));
  char b[400]; printf("%d ", fmt(b, 400, "%s %d %5.2f %c %% %-6s| %06d %x %lld %+d %e %g %p", "str", -5, 3.14159, 'z', "ab", 42, 0xbeef, -1LL << 40, 7, 1234.5, 1e-5, (void *)0x1234)); puts(b);
  printf("%d ", fmt(b, 400, "%*d|%-*d|%.*f|%.*s|%hhd|%hd|%zu|%jd|%td", 6, 1, 6, 2, 3, 2.0 / 3, 2, "xyz", 300, 70000, (size_t)9, (intmax_t)-9, (ptrdiff_t)4)); puts(b);
  printf("%2$s %1$d %3$.2f %2$s\n", 5, "pos", 1.005); printf("%Lf %.3Le %d\n", 1.5L, 123456.789L, 77); printf("%ls %lc %a %F\n", L"wide", L'q', 0.5, 1e10);
  int cnt = 0; printf("abc%n def\n", &cnt); printf("%d %d\n", two(b, "", 5, "x", 2.25, 'k'), cnt); puts(b);
  int i, h; long l; double d; float f; char s[20], c; short sh; long double ld; printf("%d ", sc("12 -99999999999 2.5 1.25 word:x ff 70000 6.75", "%d %ld %lf %f %[a-z]:%c %x %hd %Lf", &i, &l, &d, &f, s, &c, &h, &sh, &ld)); printf("%d %ld %g %g %s %c %d %d %Lg\n", i, l, d, f, s, c, h, sh, ld);
  char tn[] = "/tmp/difftest.XXXXXX"; int fd = mkstemp(tn); close(fd); unlink(tn); umask(0); fd = open(tn, O_CREAT | O_RDWR, 0640); struct stat st; fstat(fd, &st); printf("mode %o\n", st.st_mode & 0777); int d2 = fcntl(fd, F_DUPFD, 50); printf("dup %d flags %d\n", d2, fcntl(d2, F_GETFL)); fcntl(d2, F_SETFD, FD_CLOEXEC); printf("cloexec %d\n", fcntl(d2, F_GETFD)); struct flock lk = {.l_type = F_WRLCK}; printf("lock %d\n", fcntl(fd, F_SETLK, &lk)); dprintf(fd, "%d,%s,%.1f\n", 9, "dp", 0.5); int av; ioctl(fd, FIONREAD, &av); printf("fionread %d\n", av); char path[1024]; fcntl(fd, F_GETPATH, path); printf("path %d\n", strstr(path, "difftest.") != 0); lseek(fd, 0, 0); FILE *fp = fdopen(fd, "r"); printf("fscanf %d", fscanf(fp, "%d,%2s,%lf", &i, s, &d)); printf(" %d %s %g\n", i, s, d); fclose(fp); fd = openat(AT_FDCWD, tn, O_RDONLY | O_CREAT, 0600); printf("openat %d\n", fd > 0); unlink(tn);
  wchar_t w[50]; swprintf(w, 50, L"%d %ls %.2f %s", 3, L"w", 1.5, "n"); printf("%ls %zu\n", w, wcslen(w)); swscanf(L"5 6.5", L"%d %lf", &i, &d); printf("%d %g\n", i, d);
  int id = semget(IPC_PRIVATE, 1, 0600 | IPC_CREAT); union semun su = {.val = 5}; if (id >= 0) { semctl(id, 0, SETVAL, su); printf("sem %d\n", semctl(id, 0, GETVAL)); semctl(id, 0, IPC_RMID); }
  fflush(stdout); if (!fork()) { execl("/bin/echo", "echo", "a", "b", "c", "d", "e", "f", "g", "h", (char *)0); _exit(1); } wait(0); if (!fork()) { char *e[] = {"FOO=bar", 0}; execle("/usr/bin/env", "env", (char *)0, e); _exit(1); } wait(0);
  if (!fork()) { dup2(1, 2); errno = ENOENT; warn("warn %d %s", 5, "x"); errc(3, EPERM, "errc %.1f", 2.5); } int x; wait(&x); printf("exit %d\n", WEXITSTATUS(x));
}
