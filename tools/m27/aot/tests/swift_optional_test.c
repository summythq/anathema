// Build: clang -target arm64-apple-macos14 -O1 tests/swift_optional_test.c -lswiftCore -L$SDK/usr/lib/swift -o so; recompile, run: tests/swift_optional_test.expected
// What optimized Swift code does with a `lazy var x: (any P)?` nobody has read: it writes arm64's 1 for the outer nil itself
// and destroys and copies the Optional in an Optional through the metadata the runtime made (SIGSEGV in WeatherIntents).
#include <stdio.h>
#include <string.h>
typedef unsigned long W;
extern const W *swift_getTypeByMangledNameInContext(const char *, W, const void *, const void *) __attribute__((swiftcall));
extern const W intType[] __asm__("_$sSiN");
typedef __attribute__((swiftcall)) void *fn(void *, const void *, const W *);
typedef __attribute__((swiftcall)) unsigned get(const void *, const W *);
int main(void) {
  setvbuf(stdout, 0, _IONBF, 0);
  static const char *const names[] = { "ypSgSg", "s23CustomStringConvertible_pSgSg", "yXlSgSg", "s5Error_pSgSg" };
  for (int i = 0; i < 4; i++) {
    const W *t = swift_getTypeByMangledNameInContext(names[i], strlen(names[i]), 0, 0), *w = (const W *)t[-1];
    int tag = i < 2 ? 3 : 0; // the type of an existential, or the reference
    W nil[5] = { 0 }, some[5] = { 0 }, a[5], s = w[8] / 8;
    nil[tag] = 1; // some[tag] == 0: .some(nil)
    printf("%s: %lu words, nil is case %u, .some(nil) case %u\n", names[i], s, ((get *)w[11])(nil, t), ((get *)w[11])(some, t));
    ((fn *)w[1])(nil, (const void *)t, 0), puts("  destroyed");
    memset(a, 7, sizeof a), ((fn *)w[2])(a, nil, t), printf("  copied: %lx\n", a[tag]);
    ((fn *)w[3])(a, some, t), printf("  .some(nil) over it: %lx\n", a[tag]);
    ((fn *)w[5])(a, nil, t), printf("  nil over that: %lx\n", a[tag]);
    if (i) continue;
    some[0] = 42, some[3] = (W)intType;
    ((fn *)w[3])(a, some, t), printf("  42 over it: %lu %d, case %u\n", a[0], a[3] == some[3], ((get *)w[11])(a, t));
    ((fn *)w[3])(a, nil, t), printf("  nil over that: %lx\n", a[tag]);
  }
}
