// A 16-byte struct with bitfields ({?=fffs{?=b3b1b1b11}}, TemplateUI's lengths) as an ObjC result and argument: in x0 and
// x1 on arm64. The bridge took it for 20 bytes and wrote the result to where x8 still pointed; Books lost a string that
// way. Here x8 points at a live object first. Build libbf.dylib from objc_bitfield_lib.m, then:
// clang -arch arm64 -O2 tests/objc_bitfield_test.m -framework Foundation -L. -lbf -Wl,-rpath,@executable_path
#import <Foundation/Foundation.h>
#import "objc_bitfield.h"

static BFLen ask(BFLength *o, unsigned short k, void *x8) {
#ifdef __arm64__
  register void *r8 __asm__("x8") = x8;
  __asm__ volatile("" : : "r"(r8));
#endif
  return [o length:k];
}

int main(void) {
  @autoreleasepool {
    BFLength *o = [BFLength new];
    unsigned char mem[64];
    memset(mem, 0xab, sizeof mem);
    BFLen l = ask(o, 9, mem);
    int same = 1;
    for (int i = 0; i < 64; i++) same &= mem[i] == 0xab;
    printf("%g %g %g %d %d %d %d %d\n", l.a, l.b, l.c, l.s, l.f.u, l.f.m, l.f.n, l.f.r);
    printf("%s\n", [o describe:l].UTF8String);
    printf("memory at x8 %s\n", same ? "untouched" : "overwritten");
  }
  return 0;
}
