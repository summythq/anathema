// A library for lazy_absent_test.m that is gone when the test runs.
#import <Foundation/Foundation.h>
@interface Absent : NSObject
+ (int)answer;
@end
@implementation Absent
+ (int)answer { return 42; }
@end
NSString *const AbsentName = @"absent";
int absent_number(int x) { return x + 1; }
double absent_double(double x) { return x * 2; }
NSString *absent_string(void) { return @"text"; }
