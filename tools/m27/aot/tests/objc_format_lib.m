// The x86_64 side of tests/objc_format_test.m: a class whose variadic methods no table of m27aot knows.
#import <Foundation/Foundation.h>
@interface FLog : NSObject
@property(copy) NSString *last;
@property(copy) NSString *dateFormat;
@end
@implementation FLog
- (void)logLevel:(int)l inFunction:(const char *)f inFile:(const char *)file atLine:(int)line withFormat:(NSString *)fmt, ... {
  va_list ap;
  va_start(ap, fmt);
  NSString *s = [[NSString alloc] initWithFormat:fmt arguments:ap];
  va_end(ap);
  self.last = [NSString stringWithFormat:@"%d %s %s:%d %@", l, f, file, line, s];
}
- (BOOL)check:(id)what cFormat:(const char *)fmt, ... {
  char b[200];
  va_list ap;
  va_start(ap, fmt);
  vsnprintf(b, sizeof b, fmt, ap);
  va_end(ap);
  self.last = @(b);
  return what == nil;
}
// same ending, not variadic
- (NSString *)join:(NSString *)a withFormat:(NSString *)fmt { return [a stringByAppendingString:fmt]; }
- (int)count:(int)n inFormat:(id)obj { return n + (int)[[obj description] length]; }
@end
