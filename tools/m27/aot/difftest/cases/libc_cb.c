// difftest: flags=-O2
// libc and libdispatch calling back into the program, and small structs by value in the C library.
#include <Block.h>
#include <complex.h>
#include <dirent.h>
#include <dispatch/dispatch.h>
#include <fnmatch.h>
#include <ftw.h>
#include <glob.h>
#include <inttypes.h>
#include <math.h>
#include <notify.h>
#include <pthread.h>
#include <regex.h>
#include <search.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#include <xlocale.h>
static int ci(const void *a, const void *b) { return *(int *)a - *(int *)b; }
static int cr(void *t, const void *a, const void *b) { ++*(int *)t; return *(int *)b - *(int *)a; }
static int cs(const void *a, const void *b) { return strcmp(a, b); }
static void tw(const void *n, VISIT v, int l) { if (v == postorder || v == leaf) printf("%s ", *(char **)n); }
static int files; static int nf(const char *p, const struct stat *s, int f, struct FTW *w) { files += f == FTW_F && s->st_size >= 0; return w->level > 5; }
static int sel(const struct dirent *d) { return strncmp(d->d_name, "z", 1) == 0; }
static void bye(void) { puts("atexit 1"); } static void once(void) { puts("once"); } static void dtor(void *p) { printf("key dtor %s\n", (char *)p); }
static pthread_key_t key; static void *th(void *p) { pthread_setspecific(key, "v"); return (void *)((long)p * 2); }
static void app(void *c, size_t i) { __atomic_fetch_add((long *)c, i * i, 5); } static void work(void *c) { ++*(int *)c; }
static void clean(void *p) { printf("cleanup %s\n", (char *)p); } static void *canc(void *p) { pthread_cleanup_push(clean, "c"); for (;;) usleep(1000); pthread_cleanup_pop(0); return 0; }
static ssize_t cw(void *c, const char *b, int n) { *(int *)c += n; return n; }
typedef struct { float a, b, c; } v3; typedef struct { char c[24]; } st; 
int main(void) {
  setvbuf(stdout, 0, _IOLBF, 0); int v[] = {5, 2, 9, 1, 7}; qsort(v, 5, 4, ci); int k = 7, *f = bsearch(&k, v, 5, 4, ci); printf("%ld %d\n", f - v, v[4]); int calls = 0; qsort_r(v, 5, 4, &calls, cr); printf("%d %d\n", v[0], calls > 3); __block int bc = 0; qsort_b(v, 5, 4, ^(const void *a, const void *b) { bc++; return *(int *)a - *(int *)b; }); printf("%d %d\n", v[0], bc > 3); heapsort(v, 5, 4, ci); mergesort(v, 5, 4, ci); printf("%d\n", v[0]);
  void *root = 0; char *w[] = {"pear", "apple", "fig"}; for (int i = 0; i < 3; i++) tsearch(w[i], &root, cs); twalk(root, tw); puts("");
  div_t d = div(-17, 5); ldiv_t l = ldiv(-17, 5); lldiv_t q = lldiv(1LL << 40, 7); imaxdiv_t im = imaxdiv(99, 10); printf("%d %d %ld %ld %lld %lld %jd %jd\n", d.quot, d.rem, l.quot, l.rem, q.quot, q.rem, im.quot, im.rem);
  double complex z = csqrt(-4 + 3 * I), y = cexp(z) * z / (1 + 2 * I); float complex fz = cpowf(2 + I, 3); printf("%.10f %.10f %.8f %.8f %.6f %.6f %.6f\n", creal(z), cimag(z), creal(y), cimag(y), crealf(fz), cimagf(fz), cabsf(fz));
  char dir[] = "/tmp/dtdir.XXXXXX"; mkdtemp(dir); for (int i = 0; i < 4; i++) { char p[99]; snprintf(p, 99, "%s/%c%d", dir, i & 1 ? 'z' : 'a', i); fclose(fopen(p, "w")); } nftw(dir, nf, 8, FTW_PHYS); struct dirent **nl; int n = scandir(dir, &nl, sel, alphasort); printf("files %d scan %d %s %s\n", files, n, nl[0]->d_name, nl[1]->d_name); n = scandir_b(dir, &nl, ^(const struct dirent *e) { return (int)(e->d_name[0] == 'a'); }, 0); printf("scan_b %d\n", n);
  glob_t g; char p[99]; snprintf(p, 99, "%s/a*", dir); glob(p, 0, 0, &g); printf("glob %zu\n", g.gl_pathc); for (int i = 0; i < 4; i++) { snprintf(p, 99, "%s/%c%d", dir, i & 1 ? 'z' : 'a', i); unlink(p); } rmdir(dir);
  atexit(bye); atexit_b(^{ puts("atexit block"); }); pthread_once_t o = PTHREAD_ONCE_INIT; pthread_once(&o, once); pthread_once(&o, once); pthread_key_create(&key, dtor); pthread_t t; void *r; pthread_create(&t, 0, th, (void *)21); pthread_join(t, &r); printf("%ld\n", (long)r); pthread_create(&t, 0, canc, 0); usleep(5000); pthread_cancel(t); pthread_join(t, &r); printf("canceled %d\n", r == PTHREAD_CANCELED);
  long s = 0; dispatch_apply_f(100, dispatch_get_global_queue(0, 0), &s, app); printf("apply %ld\n", s); dispatch_queue_t dq = dispatch_queue_create("q", 0); int cc = 0; for (int i = 0; i < 50; i++) dispatch_async_f(dq, &cc, work); dispatch_sync_f(dq, &cc, work); printf("async %d\n", cc); static dispatch_once_t ot; __block int on = 0; for (int i = 0; i < 3; i++) dispatch_once(&ot, ^{ on++; }); dispatch_group_t gr = dispatch_group_create(); __block v3 bv = {1, 2, 3}; v3 cap = {4, 5, 6}; dispatch_group_async(gr, dq, ^{ bv.a += cap.c; }); dispatch_group_wait(gr, DISPATCH_TIME_FOREVER); printf("once %d group %.1f\n", on, bv.a); dispatch_semaphore_t sm = dispatch_semaphore_create(0); dispatch_after(dispatch_time(0, 5000000), dq, ^{ dispatch_semaphore_signal(sm); }); printf("sem %ld\n", dispatch_semaphore_wait(sm, dispatch_time(0, 5000000000LL))); dispatch_source_t ts = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, dq); __block int tick = 0; dispatch_source_set_event_handler(ts, ^{ if (++tick == 3) { dispatch_source_cancel(ts); dispatch_semaphore_signal(sm); } }); dispatch_source_set_timer(ts, dispatch_time(0, 0), 2000000, 0); dispatch_resume(ts); dispatch_semaphore_wait(sm, DISPATCH_TIME_FOREVER); printf("timer %d\n", tick);
  st (^sb)(st, int) = Block_copy(^(st a, int i) { a.c[0] += i; return a; }); st x = {"hello struct by value"}; x = sb(x, 1); printf("%s\n", x.c); v3 (^vb)(v3, float) = ^(v3 a, float m) { return (v3){a.a * m, a.b * m, a.c * m}; }; v3 vr = vb((v3){1, 2, 3}, 2.5f); printf("%g %g %g\n", vr.a, vr.b, vr.c);
  regex_t re; regmatch_t m[3]; regcomp(&re, "([a-z]+)([0-9]+)", REG_EXTENDED); printf("re %d", regexec(&re, "--ab123", 3, m, 0)); printf(" %d %d\n", (int)m[2].rm_so, (int)m[2].rm_eo); struct tm tm; time_t tt = 86400 * 365; gmtime_r(&tt, &tm); char tb[64]; strftime(tb, 64, "%Y-%m-%d %H:%M:%S %j %a", &tm); puts(tb); strptime("2020-02-29", "%Y-%m-%d", &tm); printf("%ld %d\n", (long)timegm(&tm), tm.tm_yday); int tot = 0; FILE *fw = fwopen(&tot, (int (*)(void *, const char *, int))cw); fprintf(fw, "%05d", 42); fclose(fw); printf("fwopen %d\n", tot); double ip; int ex; printf("%.6f %.6f %d %.6f %ld %.6f\n", modf(-3.75, &ip), frexp(40.0, &ex), ex, remquo(7.5, 2, &k), lrint(2.5), ldexp(0.75, 4)); printf("%.4f %.4f\n", __sincos_stret(1.0).__sinval, __sincosf_stret(2.0f).__cosval);
}
