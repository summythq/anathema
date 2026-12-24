// Private variadic methods that no table names (variadic_code in rt/aot_abi.c): revisiond died in -[PQLConnection
// execute:] and fetch:, then in +[PQLFormatInjection formatInjection:], because their arguments stayed on the arm64
// stack. `execute:` is also a plain method of other classes, so the selector alone does not tell. Build the library for x86_64, this file for arm64,
// translate it, and compare with objc_class_variadic_test.expected.
#import <Foundation/Foundation.h>

@interface PQLConnection : NSObject
- (NSString *)execute:(NSString *)f, ...;
- (NSString *)fetch:(NSString *)f, ...;
- (NSString *)fetchObjectOfClass:(Class)c sql:(NSString *)f, ...;
@end
@interface PQLConnectionChild : PQLConnection
@end
@interface PlainRunner : NSObject
- (NSString *)execute:(id)o;
@end
@interface TSSPropertyMap : NSObject
+ (instancetype)propertyMapWithPropertiesAndValues:(int)first, ...;
- (instancetype)initWithPropertiesAndValues:(int)first, ...;
@end
@interface TSSPropertySet : NSObject
- (instancetype)initWithProperties:(int)first, ...;
@end
@interface Private : NSObject
+ (NSString *)stringWithValidatedFormat:(NSString *)f validFormatSpecifiers:(NSString *)v, ...;
+ (NSString *)px_errorWithDomain:(NSString *)d code:(long)c underlyingError:(id)e userInfo:(id)u debugDescription:(NSString *)f, ...;
- (NSString *)setHandlerWithTarget:(id)t selector:(SEL)s forKey:(int)k possibleRequiredEntitlements:(NSString *)e, ...;
- (NSString *)validateClass:(NSString *)c hasInstanceMethod:(NSString *)m withFullSignature:(const char *)g, ...;
- (double)performSelector:(SEL)s withThreadKey:(NSString *)k waitTime:(double)w cancelMask:(unsigned)m count:(unsigned)n objects:(id)o, ...;
@end

// a subclass of this program's own calls the library's method through super
@interface OwnMap : TSSPropertyMap
@end
@implementation OwnMap
- (instancetype)initWithPropertiesAndValues:(int)first, ... { return [super initWithPropertiesAndValues:first, 7, 101, 0.5, 201, @"own", 0]; }
@end

@interface PQLFormatInjection : NSObject
@property (copy) NSString *sql;
+ (instancetype)formatInjection:(NSString *)f, ...;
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

int main(void) {
  setvbuf(stdout, NULL, _IONBF, 0);
  @autoreleasepool {
    PQLConnection *c = [PQLConnection new];
    printf("1 %s\n", [c execute:@"pragma none"].UTF8String);
    printf("2 %s\n", [c execute:@"a = %@, b = %d", @"text", 7].UTF8String);
    printf("3 %s\n", [c fetch:@"%@ %lld %u %.2f %@", @"x", 1LL << 40, 9u, 2.5, @"y"].UTF8String);
    printf("4 %s\n", [c fetch:@"%d %d %d %d %d %d %d %d", 1, 2, 3, 4, 5, 6, 7, 8].UTF8String);
    printf("5 %s\n", [c fetchObjectOfClass:[NSString class] sql:@"id = %lld and %@", 42LL, @"z"].UTF8String);
    printf("6 %s\n", [[PQLConnectionChild new] execute:@"child %@", @"ok"].UTF8String);
    printf("8 %s\n", [TSSPropertyMap propertyMapWithPropertiesAndValues:1, 5, 100, 2.25, 200, @"text", 2, -6, 199, 1e9, 0].description.UTF8String);
    printf("9 %s\n", [[TSSPropertyMap alloc] initWithPropertiesAndValues:150, 0.125, 250, @"o", 3, 4, 0].description.UTF8String);
    printf("10 %s\n", [OwnMap propertyMapWithPropertiesAndValues:200, @"sub", 0].description.UTF8String);
    printf("11 %s\n", [[OwnMap alloc] initWithPropertiesAndValues:4, 0].description.UTF8String);
    printf("12 %s\n", [[TSSPropertySet alloc] initWithProperties:3, 1, 4, 1, 5, 9, 2, 6, 5, 3, 0].description.UTF8String);
    Private *q = [Private new];
    printf("13 %s\n", [Private stringWithValidatedFormat:@"%@ of %d, %.1f" validFormatSpecifiers:@"<%@> ", @"3", 9, 1.5].UTF8String);
    printf("14 %s\n", [Private px_errorWithDomain:@"d" code:-3 underlyingError:@"e" userInfo:@"u" debugDescription:@"%@ %d %g", @"x", 8, 0.25].UTF8String);
    printf("15 %s\n", [q setHandlerWithTarget:@"t" selector:@selector(main) forKey:12 possibleRequiredEntitlements:@"a", @"b", @"c", nil].UTF8String);
    printf("16 %s\n", [q validateClass:@"C" hasInstanceMethod:@"m" withFullSignature:"v", "@", "i", NULL].UTF8String);
    printf("17 %g\n", [q performSelector:@selector(main) withThreadKey:@"k" waitTime:0.5 cancelMask:2 count:3 objects:@1, @2, @3]);
    printf("7 %s\n", [[PlainRunner new] execute:@(123456789)].UTF8String);
    printf("8 %s\n", [PQLFormatInjection formatInjection:@"%@ = %lld AND %.3f < %d", @"id", 1LL << 41, 0.125, 3].sql.UTF8String);
    printf("9 %s\n", [PQLFormatInjection formatInjection:@"1"].sql.UTF8String);
    NSError *e = [Shapes errorWithDomain:@"dom" code:-5 debugDescription:@"%s %g %@ %c", "text", 1.5, @[ @1 ].description.length ? @"arr" : @"", 'x'];
    printf("10 %s %ld %s\n", e.domain.UTF8String, (long)e.code, [e.userInfo[@"d"] UTF8String]);
    printf("11 %s\n", [Shapes namesOf:NSString.class, NSArray.class, NSSet.class, NSNumber.class, NSData.class, NSDate.class, nil].UTF8String);
    printf("12 %s\n", [Shapes validated:@"%@ costs %.2f" specifiers:@"%@ %f", @"tea", 2.75].UTF8String);
    printf("13 %s\n", [Shapes joined:@"100%d", @"b", @"c", @"d", @"e", @"f", @"g", nil].UTF8String);
    printf("14 %s\n", [Shapes joined:@"alone", nil].UTF8String);
    Shapes *s = [Shapes new];
    BOOL more = [s wait:0.75 count:2 reason:"%s %.1f %d", "for", 9.5, 4];
    printf("15 %d %d\n", more, [s wait:0.5 count:1 reason:"none"]);
    struct place p = {"f.m", "main", 12, 34, NULL};
    printf("16 %s\n", [s at:p level:3 say:@"%@ %.1f %ld", @"here", 6.5, 77L].UTF8String);
  }
  return 0;
}
