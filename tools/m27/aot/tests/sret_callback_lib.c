// Helper dylib for sret_callback_test.c: a native caller of a callback that returns a 32-byte struct, the way
// SpotlightIndex calls the path filter mds registers with SIPathFilterCreate (vinitContext). Each slice is plain C, so
// the compiler uses its architecture's convention: x86_64 passes the result address as a hidden first argument (rdi)
// and takes it back in rax, arm64 passes it in x8. Build:
// clang -arch arm64e -arch x86_64 -dynamiclib -O2 tests/sret_callback_lib.c -install_name @rpath/libsrcb.dylib -o libsrcb.dylib
#include <string.h>

typedef struct { unsigned long long flags, len, keep, zero; } sipf_result;
typedef sipf_result (*sipf_fn)(void *ctx, const char *path, unsigned long len, unsigned long tag);

static sipf_fn the_fn;
static void *the_ctx;

// the same name as SpotlightIndex's, so m27aot's bridge for it applies (bridge.rs SRET_CALLBACKS)
void *SIPathFilterCreate(sipf_fn fn, void *ctx) {
  the_fn = fn;
  the_ctx = ctx;
  return &the_fn;
}

// the path sits in the caller's frame next to the result, as in vinitContext
int srcb_run(const char *path, sipf_result *out) {
  char buf[64];
  strncpy(buf, path, sizeof buf - 1);
  buf[sizeof buf - 1] = 0;
  *out = the_fn(the_ctx, buf, strlen(buf), 0x78c);
  return (int)out->keep;
}
