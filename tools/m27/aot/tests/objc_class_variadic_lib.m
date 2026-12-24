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

// iWork's property map: what a value is, the property before it says; the argument list ends with property 0
@interface TSSPropertyMap : NSObject { NSMutableString *_s; }
+ (instancetype)propertyMapWithPropertiesAndValues:(int)first, ...;
- (instancetype)initWithPropertiesAndValues:(int)first, ...;
- (instancetype)initWithFirstKey:(int)first andArgumentList:(va_list)ap;
@end
@implementation TSSPropertyMap
- (instancetype)initWithFirstKey:(int)first andArgumentList:(va_list)ap {
  self = [super init];
  _s = [NSMutableString stringWithFormat:@"%@", NSStringFromClass(self.class)];
  for (int p = first; p; p = va_arg(ap, int)) {
    if (p < 100) [_s appendFormat:@" %d=%d", p, va_arg(ap, int)];
    else if (p < 200) [_s appendFormat:@" %d=%g", p, va_arg(ap, double)];
    else [_s appendFormat:@" %d=%@", p, va_arg(ap, id)];
  }
  return self;
}
- (instancetype)initWithPropertiesAndValues:(int)first, ... {
  va_list ap; va_start(ap, first); self = [self initWithFirstKey:first andArgumentList:ap]; va_end(ap); return self;
}
+ (instancetype)propertyMapWithPropertiesAndValues:(int)first, ... {
  va_list ap; va_start(ap, first); id m = [[self alloc] initWithFirstKey:first andArgumentList:ap]; va_end(ap); return m;
}
- (NSString *)description { return _s; }
@end

@interface TSSPropertySet : NSObject { NSMutableString *_s; }
- (instancetype)initWithProperties:(int)first, ...;
@end
@implementation TSSPropertySet
- (instancetype)initWithProperties:(int)first, ... {
  self = [super init]; _s = [NSMutableString stringWithString:@"set"];
  va_list ap; va_start(ap, first);
  for (int p = first; p; p = va_arg(ap, int)) [_s appendFormat:@" %d", p];
  va_end(ap); return self;
}
- (NSString *)description { return _s; }
@end

// methods known by selector alone (bridge.rs OBJC_VARIADIC_PRIVATE)
@interface Private : NSObject
@end
@implementation Private
+ (NSString *)stringWithValidatedFormat:(NSString *)f validFormatSpecifiers:(NSString *)v, ... {
  va_list ap; va_start(ap, v); NSString *s = [[NSString alloc] initWithFormat:f arguments:ap]; va_end(ap); return [v stringByAppendingString:s];
}
+ (NSString *)px_errorWithDomain:(NSString *)d code:(long)c underlyingError:(id)e userInfo:(id)u debugDescription:(NSString *)f, ... {
  va_list ap; va_start(ap, f); NSString *s = [[NSString alloc] initWithFormat:f arguments:ap]; va_end(ap);
  return [NSString stringWithFormat:@"%@ %ld %@ %@ %@", d, c, e, u, s];
}
- (NSString *)setHandlerWithTarget:(id)t selector:(SEL)s forKey:(int)k possibleRequiredEntitlements:(NSString *)e, ... {
  NSMutableString *r = [NSMutableString stringWithFormat:@"%@ %@ %d", t, NSStringFromSelector(s), k];
  va_list ap; va_start(ap, e); for (NSString *x = e; x; x = va_arg(ap, NSString *)) [r appendFormat:@" %@", x]; va_end(ap); return r;
}
- (NSString *)validateClass:(NSString *)c hasInstanceMethod:(NSString *)m withFullSignature:(const char *)g, ... {
  NSMutableString *r = [NSMutableString stringWithFormat:@"%@ %@", c, m];
  va_list ap; va_start(ap, g); for (const char *x = g; x; x = va_arg(ap, const char *)) [r appendFormat:@" %s", x]; va_end(ap); return r;
}
- (double)performSelector:(SEL)s withThreadKey:(NSString *)k waitTime:(double)w cancelMask:(unsigned)m count:(unsigned)n objects:(id)o, ... {
  double r = w + m; va_list ap; va_start(ap, o);
  for (unsigned i = 0; i < n; i++) r = r * 10 + [(i ? va_arg(ap, id) : o) intValue];
  va_end(ap); return r;
}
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
