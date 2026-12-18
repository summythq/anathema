// Plain objc_msgSendSuper, the way objc2 (Rust) sends `msg_send![super(this), ...]`: clang and Swift only ever call
// objc_msgSendSuper2. Its prototype ends in `...`, so the bridge took it for a variadic C call and read the method's
// arguments from the stack, and Tauri apps (muda's menu) died in -[NSMenuItem initWithTitle:action:keyEquivalent:]:
// "aString != nil". The calls below go to x86 methods of AppKit and Foundation (registers and stack arguments) and to
// arm methods of this program, with the lookup starting at the objc_super's class itself.
// Build: clang -target arm64-apple-macos14 -O1 tests/objc_super_test.m -framework AppKit -o ost
//   (Linux: -isysroot $SDK -fuse-ld=lld); recompile with each backend, run; the output has to match
//   tests/objc_super_test.expected.
#pragma clang diagnostic ignored "-Wobjc-designated-initializers"
#import <AppKit/AppKit.h>
#import <objc/message.h>
#import <objc/runtime.h>
#include <stdio.h>

typedef id (*init_item_fn)(struct objc_super *, SEL, id, SEL, id);
typedef id (*date_fn)(struct objc_super *, SEL, NSInteger, NSInteger, NSInteger, NSInteger, NSInteger, NSInteger,
                      NSInteger, NSInteger);
typedef long (*sum_fn)(struct objc_super *, SEL, long, long, long, long, long, double);

// a menu item whose init goes on to NSMenuItem's (x86) through objc_msgSendSuper, as muda's does
@interface ProbeItem : NSMenuItem
@end
@implementation ProbeItem
- (instancetype)initWithTitle:(NSString *)title action:(SEL)action keyEquivalent:(NSString *)key {
  struct objc_super sup = {self, [NSMenuItem class]};
  return ((init_item_fn)objc_msgSendSuper)(&sup, _cmd, [title stringByAppendingString:@" (probe)"], action, key);
}
@end

// arm classes on both sides: the lookup starts at ProbeBase (objc_msgSendSuper2 would start at its superclass)
@interface ProbeBase : NSObject
- (long)sum:(long)a b:(long)b c:(long)c d:(long)d e:(long)e f:(double)f;
@end
@implementation ProbeBase
- (long)sum:(long)a b:(long)b c:(long)c d:(long)d e:(long)e f:(double)f {
  return a + 10 * b + 100 * c + 1000 * d + 10000 * e + (long)(f * 100000);
}
@end
@interface ProbeSub : ProbeBase
@end
@implementation ProbeSub
- (long)sum:(long)a b:(long)b c:(long)c d:(long)d e:(long)e f:(double)f {
  struct objc_super sup = {self, [ProbeBase class]};
  return -((sum_fn)objc_msgSendSuper)(&sup, _cmd, a, b, c, d, e, f);
}
@end

int main(void) {
  @autoreleasepool {
    ProbeItem *item = [[ProbeItem alloc] initWithTitle:@"Quit" action:@selector(terminate:) keyEquivalent:@"q"];
    printf("1 %s|%s|%s|%d\n", item.title.UTF8String, item.keyEquivalent.UTF8String, sel_getName(item.action),
           [item isKindOfClass:[ProbeItem class]]);

    // eight integer arguments: six in x2..x7, two on the stack
    NSCalendar *cal = [NSCalendar calendarWithIdentifier:NSCalendarIdentifierGregorian];
    cal.timeZone = [NSTimeZone timeZoneForSecondsFromGMT:0];
    struct objc_super sc = {cal, object_getClass(cal)};
    NSDate *d = ((date_fn)objc_msgSendSuper)(&sc, @selector(dateWithEra:year:month:day:hour:minute:second:nanosecond:), 1,
                                             2026, 12, 16, 7, 30, 45, 0);
    printf("2 %.0f\n", d.timeIntervalSince1970);

    ProbeSub *p = [ProbeSub new];
    printf("3 %ld\n", [p sum:1 b:2 c:3 d:4 e:5 f:0.6]);
  }
  return 0;
}
