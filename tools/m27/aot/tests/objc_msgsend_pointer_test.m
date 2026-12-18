// objc_msgSend called through a function pointer, the way the Rust `objc` crate's objc_exception::try calls the
// function it is handed (`ldr x8, [x8]; ... blr x8`). The call reaches x86 objc_msgSend through the runtime's indirect
// path, not through the message-send bridge: taken as a plain C call, a method returning a struct in memory on x86_64
// (NSRect: four doubles, d0-d3 on arm64) got self where x86 objc_msgSend_stret wants the result pointer (GitLight:
// SIGSEGV at 0 in NSViewGetVisibleRect). Covered: an NSRect, an integer and a double from x86 methods, an NSRect from
// a method of this program, and objc_msgSendSuper2 through a pointer.
// Build: clang -target arm64-apple-macos14 -O1 tests/objc_msgsend_pointer_test.m -framework Foundation -o mpt
//   (Linux: -isysroot $SDK -fuse-ld=lld); recompile with each backend, run; the output has to match
//   tests/objc_msgsend_pointer_test.expected (the same file built for x86_64 gives it).
#import <Foundation/Foundation.h>
#import <objc/message.h>
#include <stdio.h>

#include <dlfcn.h>

// pointers known only at run time, as the closure's is (a pointer loaded from a bound slot would be resolved to the
// import when translating, and take the bridge)
static void *send_fn, *rect_fn, *super2_rect_fn;
// arm64 has one objc_msgSend for every return type; the x86_64 reference build needs the _stret variants for an NSRect
#ifdef __aarch64__
#define STRET ""
#else
#define STRET "_stret"
#endif

@interface Probe : NSObject
- (NSRect)box:(double)k;
@end
@implementation Probe
- (NSRect)box:(double)k {
  return NSMakeRect(k, 2 * k, 3 * k, 4 * k);
}
@end
@interface SubProbe : Probe
@end
@implementation SubProbe
- (NSRect)box:(double)k {
  return NSMakeRect(-k, -k, -k, -k);
}
@end

int main(void) {
  @autoreleasepool {
    send_fn = dlsym(RTLD_DEFAULT, "objc_msgSend");
    rect_fn = dlsym(RTLD_DEFAULT, "objc_msgSend" STRET);
    super2_rect_fn = dlsym(RTLD_DEFAULT, "objc_msgSendSuper2" STRET);
    NSValue *v = [NSValue valueWithRect:NSMakeRect(1.5, 2.5, 30, 40)];
    NSRect r = ((NSRect(*)(id, SEL))rect_fn)(v, @selector(rectValue));
    printf("1 %g %g %g %g\n", r.origin.x, r.origin.y, r.size.width, r.size.height);
    NSUInteger n = ((NSUInteger(*)(id, SEL))send_fn)(@"anathema", @selector(length));
    double d = ((double (*)(id, SEL))send_fn)(@2.25, @selector(doubleValue));
    printf("2 %lu %g\n", (unsigned long)n, d);
    Probe *p = [SubProbe new];
    NSRect b = ((NSRect(*)(id, SEL, double))rect_fn)(p, @selector(box:), 1.5);
    printf("3 %g %g %g %g\n", b.origin.x, b.origin.y, b.size.width, b.size.height);
    // objc_msgSendSuper2: the lookup starts at the superclass of the class given (Probe's box:)
    struct objc_super sup = {p, [SubProbe class]};
    NSRect s = ((NSRect(*)(struct objc_super *, SEL, double))super2_rect_fn)(&sup, @selector(box:), 2);
    printf("4 %g %g %g %g\n", s.origin.x, s.origin.y, s.size.width, s.size.height);
  }
  return 0;
}
