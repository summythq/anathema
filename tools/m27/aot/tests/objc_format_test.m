// Variadic Objective-C methods of x86_64 classes that no table knows, found by their selector and format at run time
// (rt/aot_abi.c P_MAYFMT), and methods with the same ending that are not variadic. Before, the first one printed the
// arm64 stack's arguments from the wrong places, as storeuid's logger did until it crashed.
// Build the library for x86_64 and arm64 and the program for arm64, as tests/callsite_test.c (add -framework Foundation):
//   tests/objc_format_lib.m -> libfl.dylib,  tests/objc_format_test.m -> flt
// Run:  m27aot flt -o flt.x86 --work w;  ./flt.x86 beside the x86_64 library must end in "all ok"
#import <Foundation/Foundation.h>
@interface FLog : NSObject
@property(copy) NSString *last;
@property(copy) NSString *dateFormat;
- (void)logLevel:(int)l inFunction:(const char *)f inFile:(const char *)file atLine:(int)line withFormat:(NSString *)fmt, ...;
- (BOOL)check:(id)what cFormat:(const char *)fmt, ...;
- (NSString *)join:(NSString *)a withFormat:(NSString *)fmt;
- (int)count:(int)n inFormat:(id)obj;
@end
static int bad;
static void ok(const char *what, BOOL good) { printf("%-10s %s\n", what, good ? "ok" : "WRONG"); fflush(stdout); bad |= !good; }
int main(void) {
  @autoreleasepool {
    FLog *l = [FLog new];
    [l logLevel:3 inFunction:"fn" inFile:"a.m" atLine:12 withFormat:@"%@ %d %.1f %s", @"obj", -5, 1.5, "end"];
    ok("object", [l.last isEqualToString:@"3 fn a.m:12 obj -5 1.5 end"]);
    [l logLevel:3 inFunction:"fn" inFile:"a.m" atLine:12 withFormat:@"plain"];
    ok("no args", [l.last isEqualToString:@"3 fn a.m:12 plain"]);
    BOOL r = [l check:nil cFormat:"%d %d %d %d %d %d %g", 1, 2, 3, 4, 5, 6, 7.5];
    ok("c string", r && [l.last isEqualToString:@"1 2 3 4 5 6 7.5"]);
    ok("c string 2", ![l check:l cFormat:"%s", "x"] && [l.last isEqualToString:@"x"]);
    ok("not one", [[l join:@"a" withFormat:@"%d%%"] isEqualToString:@"a%d%%"]);
    l.dateFormat = @"yyyy %Y";
    ok("property", [l.dateFormat isEqualToString:@"yyyy %Y"]);
    ok("other type", [l count:2 inFormat:@[]] == 2 + (int)[[@[] description] length] && [l count:2 inFormat:nil] == 2);
    puts(bad ? "FAILED" : "all ok");
  }
  return bad;
}
