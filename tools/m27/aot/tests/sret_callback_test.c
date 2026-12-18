// A callback of this program that native code calls for a struct returned in memory (sret_callback_lib.c). x86 callers
// pass the result address in rdi, arm64 code expects it in x8: entered the generic way, the callback took the result
// buffer for its first argument. mds died that way in objc_msgSend on every Spotlight query (its path filter, called by
// SpotlightIndex). Every line must match the native run (sret_callback_test.expected). Build and run, in a directory
// with libsrcb.dylib built from sret_callback_lib.c:
// clang -arch arm64e -O2 tests/sret_callback_test.c -L. -lsrcb -Wl,-rpath,@executable_path -o srcb
// m27aot srcb -o srcb.x86 --work srcb.work; arch -x86_64 ./srcb.x86; ./srcb
#include <stdio.h>
#include <string.h>

typedef struct { unsigned long long flags, len, keep, zero; } sipf_result;
typedef sipf_result (*sipf_fn)(void *ctx, const char *path, unsigned long len, unsigned long tag);
extern void *SIPathFilterCreate(sipf_fn fn, void *ctx);
extern int srcb_run(const char *path, sipf_result *out);

struct filter { const char *prefix; unsigned long long magic; };

static sipf_result filter_path(void *ctx, const char *path, unsigned long len, unsigned long tag) {
  struct filter *f = ctx;
  sipf_result r = {f->magic ^ tag, len, strncmp(path, f->prefix, strlen(f->prefix)) == 0, 0};
  return r;
}

int main(void) {
  struct filter f = {"/Users/", 0xc000000861800000ull};
  if (!SIPathFilterCreate(filter_path, &f)) return 1;
  const char *paths[] = {"/Users/anathema", "/System/Library", "/Users/anathema/Documents/a-long-name.txt"};
  for (int i = 0; i < 3; i++) {
    sipf_result r = {1, 1, 1, 1};
    int keep = srcb_run(paths[i], &r);
    printf("%s keep %d flags %llx len %llu zero %llu\n", paths[i], keep, r.flags, r.len, r.zero);
  }
  return 0;
}
