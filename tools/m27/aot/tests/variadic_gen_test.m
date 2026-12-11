// Variadics the header scan used to miss. Build:
// clang -arch arm64 -O2 -fobjc-arc tests/variadic_gen_test.m -framework AppKit -framework SystemConfiguration
#import <AppKit/AppKit.h>
#import <SystemConfiguration/SystemConfiguration.h>

int main(int argc, char **argv) {
  @autoreleasepool {
    NSView *a = [NSView new], *b = [NSView new], *c = [NSView new];
    NSDictionary *d = NSDictionaryOfVariableBindings(a, b, c);
    NSArray *keys = [[d allKeys] sortedArrayUsingSelector:@selector(compare:)];
    printf("1 %lu %s %d\n", (unsigned long)d.count, [[keys componentsJoinedByString:@","] UTF8String], d[@"b"] == b);
    CFStringRef k = SCDynamicStoreKeyCreate(NULL, CFSTR("%@/%@/%d-%s"), CFSTR("State"), CFSTR("Network"), 42 * argc, "x");
    printf("2 %s\n", [(__bridge NSString *)k UTF8String]);
    CFRelease(k);
  }
  return 0;
}
