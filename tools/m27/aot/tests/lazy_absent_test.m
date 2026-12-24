// A lazily loaded library that this macOS doesn't have (Preview's CoreUSDEdit: opening a menu ended it in dyld, "lazy load of
// ... failed"). Translated, its classes are nil, its functions return 0 and its constants are 0. Build, then run without the library:
//   clang -arch arm64e -arch x86_64 -dynamiclib -O2 tests/lazy_absent_lib.m -framework Foundation -install_name /tmp/la/liba.dylib -o /tmp/la/liba.dylib
//   clang -arch arm64e -mmacosx-version-min=27.0 -O2 tests/lazy_absent_test.m -framework Foundation -L/tmp/la -Wl,-lazy-la -o /tmp/la/t
//   m27aot /tmp/la/t -o /tmp/la/t.x86; rm /tmp/la/liba.dylib; /tmp/la/t.x86   (macOS 27 only; with the library: 0, 42 1, 6 3, 0 0)
#import <Foundation/Foundation.h>
@interface Absent : NSObject
+ (int)answer;
@end
extern NSString *const AbsentName;
int absent_number(int x);
double absent_double(double x);
NSString *absent_string(void);

int main(void) {
  @autoreleasepool {
    setvbuf(stdout, NULL, _IONBF, 0);
    printf("kind of %d\n", [@"x" isKindOfClass:[Absent class]]);
    printf("answer %d object %d\n", [Absent answer], [Absent new] != nil);
    printf("number %d double %g\n", absent_number(5), absent_double(1.5));
    printf("string %d name %d\n", absent_string() == nil, AbsentName == nil);
  }
  return 0;
}
