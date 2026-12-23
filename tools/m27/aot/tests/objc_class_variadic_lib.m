// Native x86_64 half of objc_class_variadic_test.m: classes shaped like private ones whose variadic methods no table of
// m27aot names (rt/aot_abi.c sees them by their code), and another class with a plain method of the same name.
// The method bodies only write down what arrived.
#import <Foundation/Foundation.h>

@interface PQLConnection : NSObject
- (NSString *)execute:(NSString *)f, ...;
- (NSString *)fetch:(NSString *)f, ...;
- (NSString *)fetchObjectOfClass:(Class)c sql:(NSString *)f, ...;
@end
@implementation PQLConnection
- (NSString *)execute:(NSString *)f, ... {
  va_list ap; va_start(ap, f); NSString *s = [[NSString alloc] initWithFormat:f arguments:ap]; va_end(ap); return s;
}
- (NSString *)fetch:(NSString *)f, ... {
  va_list ap; va_start(ap, f); NSString *s = [[NSString alloc] initWithFormat:f arguments:ap]; va_end(ap); return s;
}
- (NSString *)fetchObjectOfClass:(Class)c sql:(NSString *)f, ... {
  va_list ap; va_start(ap, f); NSString *s = [[NSString alloc] initWithFormat:f arguments:ap]; va_end(ap);
  return [NSString stringWithFormat:@"%@ %@", NSStringFromClass(c), s];
}
@end

// a subclass inherits the variadic methods
@interface PQLConnectionChild : PQLConnection
@end
@implementation PQLConnectionChild
@end

// the same selector, not variadic: the argument is any object and must arrive untouched
@interface PlainRunner : NSObject
- (NSString *)execute:(id)o;
@end
@implementation PlainRunner
- (NSString *)execute:(id)o { return [NSString stringWithFormat:@"plain %@", [o isKindOfClass:NSNumber.class] ? o : @"?"]; }
@end

#define FORMAT(f) ({ va_list ap; va_start(ap, f); NSString *s = [[NSString alloc] initWithFormat:f arguments:ap]; va_end(ap); s; })
@interface PQLFormatInjection : NSObject
@property (copy) NSString *sql;
+ (instancetype)formatInjection:(NSString *)f, ...;
@end
@implementation PQLFormatInjection
+ (instancetype)formatInjection:(NSString *)f, ... { PQLFormatInjection *i = [self new]; i.sql = FORMAT(f); return i; }
@end

struct place { const char *file, *function; long line, column; void *where; };
@interface Shapes : NSObject
+ (NSError *)errorWithDomain:(NSString *)d code:(long)c debugDescription:(NSString *)f, ...;
+ (NSString *)namesOf:(Class)c, ...;
+ (NSString *)validated:(NSString *)f specifiers:(NSString *)v, ...;
+ (NSString *)joined:(NSString *)first, ...;
- (BOOL)wait:(double)t count:(int)n reason:(const char *)f, ...;
- (NSString *)at:(struct place)p level:(long)l say:(NSString *)f, ...;
@end
@implementation Shapes
+ (NSError *)errorWithDomain:(NSString *)d code:(long)c debugDescription:(NSString *)f, ... {
  return [NSError errorWithDomain:d code:c userInfo:@{@"d" : FORMAT(f)}];
}
+ (NSString *)namesOf:(Class)c, ... {
  NSMutableArray *a = [NSMutableArray array];
  va_list ap; va_start(ap, c); for (; c; c = va_arg(ap, Class)) [a addObject:NSStringFromClass(c)]; va_end(ap);
  return [a componentsJoinedByString:@" "];
}
+ (NSString *)validated:(NSString *)f specifiers:(NSString *)v, ... {
  va_list ap; va_start(ap, v); NSString *s = [[NSString alloc] initWithFormat:f arguments:ap]; va_end(ap); return s;
}
+ (NSString *)joined:(NSString *)first, ... {
  NSMutableArray *a = [NSMutableArray array];
  va_list ap; va_start(ap, first); for (NSString *o = first; o; o = va_arg(ap, NSString *)) [a addObject:o]; va_end(ap);
  return [a componentsJoinedByString:@"|"];
}
- (BOOL)wait:(double)t count:(int)n reason:(const char *)f, ... {
  char b[200]; va_list ap; va_start(ap, f); vsnprintf(b, sizeof b, f, ap); va_end(ap);
  printf("wait %.2f %d %s\n", t, n, b);
  return n > 1;
}
- (NSString *)at:(struct place)p level:(long)l say:(NSString *)f, ... {
  return [NSString stringWithFormat:@"%s:%ld:%ld %ld %@", p.file, p.line, p.column, l, FORMAT(f)];
}
@end
