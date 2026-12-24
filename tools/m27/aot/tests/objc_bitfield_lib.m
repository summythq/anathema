// Universal helper dylib for objc_bitfield_test.m: methods that return and take a 16-byte struct with bitfields in it.
// Build: clang -arch arm64 -arch x86_64 -dynamiclib -O2 tests/objc_bitfield_lib.m -framework Foundation
//   -install_name @rpath/libbf.dylib -o libbf.dylib
#import <Foundation/Foundation.h>
#import "objc_bitfield.h"

@implementation BFLength
- (BFLen)length:(unsigned short)k {
  return (BFLen){k, 2.5f, -3, -77, {5, 1, 0, 1234}};
}
- (NSString *)describe:(BFLen)l {
  return [NSString stringWithFormat:@"%g %g %g %d %d %d %d %d", l.a, l.b, l.c, l.s, l.f.u, l.f.m, l.f.n, l.f.r];
}
@end
