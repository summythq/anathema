// System code calls methods and blocks of this program with every shape of struct argument and result: objc::needs_typed decides
// for each whether the registers map one to one or the entry converts by signature. NSInvocation places the arguments by the
// method's signature as compiled code does, and imp_implementationWithBlock gets the same values to a block.
// clang -framework Foundation entry_shapes_test.m; the output must be entry_shapes_test.expected, built for
// x86_64 and translated. Built for arm64, dq and qd say 4021000022.0 and 4021000071.5 in the third column: x86_64's NSInvocation itself
// loses the double after a struct of a double and an integer.
#import <Foundation/Foundation.h>
#import <objc/runtime.h>
typedef struct { double x, y; } P2; typedef struct { double x, y, w, h; } R4; typedef struct { float a, b; } F2; typedef struct { float a, b, c; } F3;
typedef struct { double d; long q; } DQ; typedef struct { long q; double d; } QD; typedef struct { int i; float f; } IF; typedef struct { long a, b, c; } Q3;
typedef struct { float f; } F1; typedef struct { char c; char *p; } CP; typedef struct { int v[4]; } I4; typedef struct { short a, b, c; } S3; typedef struct { long q; int i; } QI;
#define SHAPES(X) \
  X(range, NSRange, ((NSRange){3, 4}), v.location * 10 + v.length) X(point, P2, ((P2){1.5, 2.5}), v.x * 10 + v.y) X(rect, R4, ((R4){1, 2, 3, 4}), v.x * 1000 + v.y * 100 + v.w * 10 + v.h) \
  X(floats2, F2, ((F2){1.5f, 2.5f}), v.a * 10 + v.b) X(floats3, F3, ((F3){1.5f, 2.5f, 3.5f}), v.a * 100 + v.b * 10 + v.c) X(dq, DQ, ((DQ){1.5, 7}), v.d * 10 + v.q) \
  X(qd, QD, ((QD){7, 1.5}), v.q * 10 + v.d) X(intfloat, IF, ((IF){7, 1.5f}), v.i * 10 + v.f) X(longs3, Q3, ((Q3){1, 2, 3}), v.a * 100 + v.b * 10 + v.c) \
  X(float1, F1, ((F1){1.5f}), v.f) X(charptr, CP, ((CP){'a', (char *)16}), v.c + (long)v.p) X(ints4, I4, ((I4){{1, 2, 3, 4}}), v.v[0] * 1000 + v.v[1] * 100 + v.v[2] * 10 + v.v[3]) \
  X(shorts3, S3, ((S3){1, -2, 3}), v.a * 100 + v.b * 10 + v.c) X(longint, QI, ((QI){5, -6}), v.q * 10 + v.i)
@interface T : NSObject @end
@implementation T
// alone; behind three words, where a struct of two words no longer fits x86_64's registers and the last argument does; behind doubles; returned
#define M(n, t, val, e) \
  - (double)n:(t)v { return e; } \
  - (double)n:(long)a b:(long)b c:(long)c v:(t)v last:(long)z { return (e) + a * 1e6 + b * 1e7 + c * 1e8 + z * 1e9; } \
  - (double)n:(double)a d:(double)b v:(t)v last:(double)z { return (e) + a * 1e6 + b * 1e7 + z * 1e9; } \
  - (t)n##Back:(t)v { return v; }
SHAPES(M)
@end
static NSInvocation *inv(id o, SEL s) { NSInvocation *i = [NSInvocation invocationWithMethodSignature:[o methodSignatureForSelector:s]]; i.target = o; i.selector = s; return i; }
static double run(NSInvocation *i) { double r = 0; [i invoke]; [i getReturnValue:&r]; return r; }
@protocol B @optional
#define PB(n, t, val, e) - (double)n##Block:(t)v; - (double)n##Block:(long)a b:(long)b v:(t)v last:(long)z;
SHAPES(PB)
@end
int main(void) { @autoreleasepool {
    T *o = [T new]; long a = 1, b = 2, c = 3, z = 4; double da = 1, db = 2, dz = 4;
#define RUN(n, t, val, e) { \
    t v = val, w = v; double r1, r2, r3, r5, r6; \
    NSInvocation *i = inv(o, @selector(n:)); [i setArgument:&v atIndex:2]; r1 = run(i); \
    i = inv(o, @selector(n:b:c:v:last:)); [i setArgument:&a atIndex:2]; [i setArgument:&b atIndex:3]; [i setArgument:&c atIndex:4]; [i setArgument:&v atIndex:5]; [i setArgument:&z atIndex:6]; r2 = run(i); \
    i = inv(o, @selector(n:d:v:last:)); [i setArgument:&da atIndex:2]; [i setArgument:&db atIndex:3]; [i setArgument:&v atIndex:4]; [i setArgument:&dz atIndex:5]; r3 = run(i); \
    i = inv(o, @selector(n##Back:)); [i setArgument:&v atIndex:2]; [i invoke]; memset(&v, 0, sizeof v); [i getReturnValue:&v]; double r4 = e; v = w; \
    char enc[256]; snprintf(enc, sizeof enc, "d@:%s", @encode(t)); \
    class_addMethod([T class], @selector(n##Block:), imp_implementationWithBlock(^double(id s, t v) { return e; }), enc); \
    i = inv(o, @selector(n##Block:)); [i setArgument:&v atIndex:2]; r5 = run(i); \
    snprintf(enc, sizeof enc, "d@:qq%sq", @encode(t)); \
    class_addMethod([T class], @selector(n##Block:b:v:last:), imp_implementationWithBlock(^double(id s, long a, long b, t v, long z) { return (e) + a * 1e6 + b * 1e7 + z * 1e9; }), enc); \
    i = inv(o, @selector(n##Block:b:v:last:)); [i setArgument:&a atIndex:2]; [i setArgument:&b atIndex:3]; [i setArgument:&v atIndex:4]; [i setArgument:&z atIndex:5]; r6 = run(i); \
    printf("%-9s %.1f %.1f %.1f %.1f %.1f %.1f\n", #n, r1, r2, r3, r4, r5, r6); }
    SHAPES(RUN)
    __block double s = 0; NSMutableIndexSet *m = [NSMutableIndexSet indexSetWithIndexesInRange:NSMakeRange(2, 3)]; [m addIndexesInRange:NSMakeRange(9, 5)];
    [m enumerateRangesUsingBlock:^(NSRange r, BOOL *stop) { s = s * 100 + r.location * 10 + r.length; *stop = r.location == 9; }]; printf("ranges    %.0f\n", s);
} return 0; }
