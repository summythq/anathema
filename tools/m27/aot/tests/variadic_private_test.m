// Private variadics with no SDK header, against the real libraries: key/value lists (values may be 0 or nil, doubles
// travel in xmm registers), the XPC format language and the formats typed by their valid-specifiers argument.
// The translated binary must print what the arm64 one does. Build:
// SDK=$(xcrun --show-sdk-path); clang -arch arm64 -O2 -fobjc-arc tests/variadic_private_test.m -framework Foundation \
//   -framework CloudKit -F $SDK/System/Library/PrivateFrameworks -framework IMFoundation -framework ApplePushService \
//   -framework CoreUtils -framework PhotoFoundation -framework NotesSupport -framework NotesUI -framework PassKitCore \
//   -Wl,-client_name,Notes    (NotesUI only lets its listed clients link)
#import <Foundation/Foundation.h>
#import <xpc/xpc.h>

extern BOOL IMInsertStringsToXPCDictionary(xpc_object_t, const char *, ...);
extern BOOL IMInsertBoolsToXPCDictionary(xpc_object_t, const char *, ...);
extern BOOL APSInsertIntsToXPCDictionary(xpc_object_t, const char *, ...);
extern BOOL APSInsertDatasToXPCDictionary(xpc_object_t, const char *, ...);
extern BOOL APSInsertDoublesToXPCDictionary(xpc_object_t, const char *, ...);
extern xpc_object_t xpc_create_with_format(const char *, ...);
extern CFStringRef CFStringCreateF(OSStatus *, const char *, ...);
extern NSError *NSErrorF(NSString *, OSStatus, const char *, ...);
extern NSString *PFStringWithValidatedFormat(NSString *, NSString *, ...);
extern NSString *CKLocalizedString(NSString *, NSString *, ...);
extern NSString *ICKeyPathFromSelectors(SEL, ...);
extern NSString *__ICAccessibilityStringForVariables(BOOL, NSString *, ...);
extern NSString *_PKEnumValueToString(long, NSString *, NSString *, ...);

static void dump(const char *tag, xpc_object_t o) {
  NSMutableArray *a = [NSMutableArray new];
  xpc_dictionary_apply(o, ^bool(const char *k, xpc_object_t v) {
    xpc_type_t t = xpc_get_type(v);
    NSString *s = t == XPC_TYPE_STRING ? @(xpc_string_get_string_ptr(v))
      : t == XPC_TYPE_BOOL ? (xpc_bool_get_value(v) ? @"yes" : @"no")
      : t == XPC_TYPE_INT64 ? @(xpc_int64_get_value(v)).stringValue
      : t == XPC_TYPE_UINT64 ? @(xpc_uint64_get_value(v)).stringValue
      : t == XPC_TYPE_DOUBLE ? @(xpc_double_get_value(v)).stringValue
      : t == XPC_TYPE_DATA ? [NSString stringWithFormat:@"data:%zu", xpc_data_get_length(v)] : @"?";
    [a addObject:[NSString stringWithFormat:@"%s=%@", k, s]];
    return true;
  });
  [a sortUsingSelector:@selector(compare:)];
  printf("%s %s\n", tag, [a componentsJoinedByString:@" "].UTF8String);
}

int main(int argc, char **argv) {
  @autoreleasepool {
    xpc_object_t d = xpc_dictionary_create(NULL, NULL, 0);
    BOOL ok = IMInsertStringsToXPCDictionary(d, "a", "1", "b", "2", "c", "3", "d", "4", "e", "5", "f", "6", "g", "7",
      "h", "8", "i", "9", "j", "10", "k", "11", "l", "12", "m", "13", NULL);
    printf("0 %d\n", ok);
    dump("1", d);

    d = xpc_dictionary_create(NULL, NULL, 0);
    IMInsertBoolsToXPCDictionary(d, "a", argc, "b", 0, "c", argc, "d", 0, "e", 0, "f", 0, "g", 0, "h", 0, "i", 0,
      "j", 0, "k", 0, "l", 0, "m", argc, NULL);
    APSInsertIntsToXPCDictionary(d, "n", -3 * argc, "o", 0, "p", 7, NULL);
    APSInsertDatasToXPCDictionary(d, "q", (NSData *)nil, "r", [@"abc" dataUsingEncoding:NSUTF8StringEncoding], NULL);
    dump("2", d);

    d = xpc_dictionary_create(NULL, NULL, 0);
    APSInsertDoublesToXPCDictionary(d, "a", 1.5 * argc, "b", 2.5, "c", 0.0, "d", 4.5, "e", 5.5, "f", 6.5, "g", 7.5,
      "h", 8.5, "i", 9.5, "j", 10.5, "k", 11.5, "l", 12.5, NULL);
    dump("3", d);
    APSInsertDoublesToXPCDictionary(d, NULL);

    xpc_object_t x = xpc_create_with_format("{a: %uint64, b: %double, c: %string, d: %data/length, e: %bool, "
      "f: %int64, g: %double, h: %int64, i: %string}", (uint64_t)5 * argc, 2.25, "str", "wxyz", (size_t)4, true,
      (int64_t)-9, 3.75, (int64_t)11, "end");
    if (x) dump("4", x); else printf("4 (null)\n");

    OSStatus err = 0;
    CFStringRef s = CFStringCreateF(&err, "%s %@ %d %.2f %lld %d %d %d %d", "cu", @"obj", 42 * argc, 2.5, -5ll, 1, 2, 3, 4);
    printf("5 %d %s\n", (int)err, ((__bridge NSString *)s).UTF8String);
    CFRelease(s);
    NSError *e = NSErrorF(@"dom", -1 * argc, "%s=%d %@", "n", 3, @"x");
    printf("6 %ld %s\n", (long)e.code, [e.userInfo[NSLocalizedDescriptionKey] UTF8String]);
    printf("7 %s\n", PFStringWithValidatedFormat(@"%@ %d %.1f", @"%@ %d %f", @"v", 8 * argc, 0.5).UTF8String);
    printf("8 %s\n", CKLocalizedString(@"%@ %lu %.3f", @"%@ %lu %f", @"ck", 9ul * argc, 1.125).UTF8String);
    printf("9 %s\n", CKLocalizedString(@"PLAIN_KEY", @"").UTF8String);
    printf("10 %s\n", ICKeyPathFromSelectors(@selector(length), @selector(description), @selector(hash), NULL).UTF8String);
    printf("11 %s\n", __ICAccessibilityStringForVariables(argc, @"a", @"b", (id)nil, @"c", (id)nil, @"d", @"e", @"f", @"g",
      @"h", @"i", (id)nil, @"j", @"__ICAccessibilityStringForVariablesSentinel").UTF8String);
    printf("12 %s\n", _PKEnumValueToString(30 * argc, @"Kind", @"Zero, One, Two, Three", 0, 10, 20, 30).UTF8String);
  }
  return 0;
}
