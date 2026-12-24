// The first message to a class runs its +initialize, which may run code of the translated program: here a hook that gets
// a number that is no address as its second argument. The runtime then took that for the message's selector (Books died in
// strcmp on opening a book). Build the library for x86_64, this file for arm64, translate it, and compare with
// objc_initialize_test.expected.
#import <Foundation/Foundation.h>
extern void (*initialize_hook)(long, unsigned long);
@interface First : NSObject
+ (NSString *)say:(NSString *)s;
@end
static void hook(long a, unsigned long b) { printf("hook %ld %lx\n", a, b); }
int main(void) {
  @autoreleasepool {
    initialize_hook = hook;
    printf("%s\n", [First say:@"one"].UTF8String);
    printf("%s\n", [First say:@"two"].UTF8String);
  }
  return 0;
}
