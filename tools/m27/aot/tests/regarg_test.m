// Register-argument reference counting. The arm64 libobjc exports objc_retain_xN / objc_release_xN for x0-x15 and
// x19-x28 (the plain function with the object in xN, so clang skips a `mov x0, xN`); no x86_64 libobjc has them, and
// m27aot used to leave their binds NULL (importcheck weakened them), so the first call faulted. Each line must match
// the native run: the same object comes back from a retain, the retain count moves by one, the last release deallocates,
// and nil and tagged pointers are left alone. Build and run:
// clang -arch arm64e -O2 -fno-objc-arc tests/regarg_test.m -framework Foundation -o /tmp/rat
// m27aot /tmp/rat -o /tmp/rat.x86 --work /tmp/rat.work; arch -x86_64 /tmp/rat.x86 > /tmp/rat.out86; /tmp/rat > /tmp/rat.out; cmp /tmp/rat.out /tmp/rat.out86
// The translated binary must not import any `_xN` name: python3 tools/m27/importcheck.py check /tmp/rat.x86 (0 imports)
#import <Foundation/Foundation.h>

// t_retain_xN(obj) / t_release_xN(obj): move x0 into xN, call the register-argument entry point, keep every
// callee-saved register the call may have clobbered (xN itself is one of x19-x28 for N >= 19)
#define WRAP(kind, n)                                                                                          \
  __asm__(".text\n.p2align 2\n.globl _t_" #kind "_x" #n "\n_t_" #kind "_x" #n ":\n"                          \
          "\tstp x29, x30, [sp, #-96]!\n\tmov x29, sp\n\tstp x19, x20, [sp, #16]\n\tstp x21, x22, [sp, #32]\n" \
          "\tstp x23, x24, [sp, #48]\n\tstp x25, x26, [sp, #64]\n\tstp x27, x28, [sp, #80]\n"                  \
          "\tmov x" #n ", x0\n\tbl _objc_" #kind "_x" #n "\n"                                                  \
          "\tldp x19, x20, [sp, #16]\n\tldp x21, x22, [sp, #32]\n\tldp x23, x24, [sp, #48]\n"                  \
          "\tldp x25, x26, [sp, #64]\n\tldp x27, x28, [sp, #80]\n\tldp x29, x30, [sp], #96\n\tret\n");       \
  id t_retain_x##n(id);                                                                                        \
  void t_release_x##n(id);

#define EACH(f) f(0) f(1) f(2) f(3) f(4) f(5) f(6) f(7) f(8) f(9) f(10) f(11) f(12) f(13) f(14) f(15) \
                f(19) f(20) f(21) f(22) f(23) f(24) f(25) f(26) f(27) f(28)
#define RETAIN(n) WRAP(retain, n)
#define RELEASE(n) WRAP(release, n)
EACH(RETAIN)
EACH(RELEASE)
#undef RETAIN
#undef RELEASE

// The entry points reached through a pointer: the address from the GOT slot of the stub (xpaci drops the arm64e
// signature), called with the object in x8 / x23 (t_call_xN(obj, fn) moves x0 into xN and does blr x1)
__asm__(".text\n.p2align 2\n"
        ".globl _t_got_retain_x8\n_t_got_retain_x8:\n"
        "\tadrp x0, _objc_retain_x8@GOTPAGE\n\tldr x0, [x0, _objc_retain_x8@GOTPAGEOFF]\n\txpaci x0\n\tret\n"
        ".globl _t_got_release_x23\n_t_got_release_x23:\n"
        "\tadrp x0, _objc_release_x23@GOTPAGE\n\tldr x0, [x0, _objc_release_x23@GOTPAGEOFF]\n\txpaci x0\n\tret\n"
        ".globl _t_call_x8\n_t_call_x8:\n"
        "\tstp x29, x30, [sp, #-16]!\n\tmov x29, sp\n\tmov x8, x0\n\tblr x1\n\tldp x29, x30, [sp], #16\n\tret\n"
        ".globl _t_call_x23\n_t_call_x23:\n"
        "\tstp x29, x30, [sp, #-32]!\n\tmov x29, sp\n\tstr x23, [sp, #16]\n\tmov x23, x0\n\tblr x1\n"
        "\tldr x23, [sp, #16]\n\tldp x29, x30, [sp], #32\n\tret\n");
void *t_got_retain_x8(void);
void *t_got_release_x23(void);
id t_call_x8(id, void *);
void t_call_x23(id, void *);

static int deallocs;
@interface Probe : NSObject
@end
@implementation Probe
- (void)dealloc {
  deallocs++;
  [super dealloc];
}
@end

typedef struct { const char *n; id (*rt)(id); void (*rl)(id); } Entry;
#define ENTRY(n) { "x" #n, t_retain_x##n, t_release_x##n },
static const Entry T[] = { EACH(ENTRY) };

int main(void) {
  setbuf(stdout, NULL);
  @autoreleasepool {
    Probe *p = [[Probe alloc] init];
    printf("start rc %lu\n", (unsigned long)[p retainCount]);
    for (unsigned i = 0; i < sizeof T / sizeof T[0]; i++) {
      id r = T[i].rt(p);
      printf("%s retain same %d rc %lu\n", T[i].n, r == p, (unsigned long)[p retainCount]);
      T[i].rl(p);
      printf("%s release rc %lu deallocs %d\n", T[i].n, (unsigned long)[p retainCount], deallocs);
    }
    // several in flight, released through other registers than they were retained through
    T[8].rt(p);
    T[20].rt(p);
    T[3].rt(p);
    printf("three more rc %lu\n", (unsigned long)[p retainCount]);
    T[25].rl(p);
    T[1].rl(p);
    T[13].rl(p);
    printf("back rc %lu deallocs %d\n", (unsigned long)[p retainCount], deallocs);
    // nil and tagged pointers (an NSNumber small enough to live in the pointer) are left alone
    printf("nil %p\n", (void *)T[8].rt(nil));
    T[9].rl(nil);
    id n = [NSNumber numberWithInt:7];
    printf("tagged same %d %d\n", T[19].rt(n) == n, (int)[n intValue]);
    T[19].rl(n);
    // through function pointers
    void *rt8 = t_got_retain_x8(), *rl23 = t_got_release_x23();
    printf("pointers %d %d\n", rt8 != NULL, rl23 != NULL);
    id same = t_call_x8(p, rt8);
    printf("ptr retain same %d rc %lu\n", same == p, (unsigned long)[p retainCount]);
    t_call_x23(p, rl23);
    printf("ptr release rc %lu\n", (unsigned long)[p retainCount]);
    // the last release deallocates
    T[4].rl(p);
    printf("deallocs %d\n", deallocs);
  }
  return 0;
}
