// Universal helper dylib for objc_packed_test.m: a method whose stack arguments are packed on arm64.
// Build: clang -arch arm64 -arch x86_64 -dynamiclib -O2 tests/objc_packed_lib.m -framework Foundation
//   -install_name @rpath/libpk.dylib -o libpk.dylib
#import <Foundation/Foundation.h>

@interface PKProbe : NSObject
+ (NSString *)a:(long)a b:(long)b c:(long)c d:(long)d e:(long)e f:(long)f g:(BOOL)g h:(int)h i:(BOOL)i
              j:(short)j k:(float)k l:(unsigned char)l;
@end
@implementation PKProbe
+ (NSString *)a:(long)a b:(long)b c:(long)c d:(long)d e:(long)e f:(long)f g:(BOOL)g h:(int)h i:(BOOL)i
              j:(short)j k:(float)k l:(unsigned char)l {
  return [NSString stringWithFormat:@"%ld %ld %ld %ld %ld %ld %d %d %d %d %g %d", a, b, c, d, e, f, g, h, i, j, k, l];
}
@end
