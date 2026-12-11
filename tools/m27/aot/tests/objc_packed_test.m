// ObjC methods with a narrow argument past the eighth register (self and _cmd count): Apple arm64 packs it
// on the stack. Build libpk.dylib from objc_packed_lib.m, then:
// clang -arch arm64 -O2 tests/objc_packed_test.m -framework AppKit -L. -lpk -Wl,-rpath,@executable_path
#import <AppKit/AppKit.h>

@interface PKProbe : NSObject
+ (NSString *)a:(long)a b:(long)b c:(long)c d:(long)d e:(long)e f:(long)f g:(BOOL)g h:(int)h i:(BOOL)i
              j:(short)j k:(float)k l:(unsigned char)l;
@end

int main(void) {
  @autoreleasepool {
    // isPlanar is the eighth method argument, the first on the stack; bytesPerRow and bitsPerPixel follow
    NSBitmapImageRep *r = [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:NULL pixelsWide:5 pixelsHigh:3
        bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace
        bytesPerRow:0 bitsPerPixel:0];
    printf("1 %ld %ld %ld %ld %d %d %ld\n", (long)r.pixelsWide, (long)r.pixelsHigh, (long)r.bitsPerPixel,
           (long)r.bytesPerRow, r.hasAlpha, r.isPlanar, (long)r.samplesPerPixel);
    NSBitmapImageRep *p = [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:NULL pixelsWide:4 pixelsHigh:2
        bitsPerSample:8 samplesPerPixel:3 hasAlpha:NO isPlanar:YES colorSpaceName:NSDeviceRGBColorSpace
        bytesPerRow:4 bitsPerPixel:8];
    printf("2 %ld %ld %d %d\n", (long)p.bytesPerRow, (long)p.bitsPerPixel, p.isPlanar, p.hasAlpha);
    // g, h, i, j and l are packed into the stack words after the register arguments
    printf("3 %s\n", [PKProbe a:1 b:2 c:3 d:4 e:5 f:6 g:YES h:-7 i:YES j:-300 k:2.5f l:200].UTF8String);
  }
  return 0;
}
