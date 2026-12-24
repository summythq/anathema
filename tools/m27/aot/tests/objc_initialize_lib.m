// Native x86_64 half of objc_initialize_test.m: classes whose +initialize calls back into the translated program.
#import <Foundation/Foundation.h>
void (*initialize_hook)(long, unsigned long);
@interface First : NSObject
+ (NSString *)say:(NSString *)s;
@end
@implementation First
+ (void)initialize { if (initialize_hook) initialize_hook(1, 0x80000000000000); }
+ (NSString *)say:(NSString *)s { return [@"said " stringByAppendingString:s]; }
@end
