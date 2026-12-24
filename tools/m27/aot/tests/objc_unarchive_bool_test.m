// BOOL in NSArchiver data. An Intel Mac writes it as `c`, arm64 code asks for `B`: arm64's Foundation reads that, x86_64's
// raises NSArchiverArchiveInconsistency (Grapher at launch, rt/aot_rt.c aot_unarchive_bools). Also what the program
// writes itself, as `B`, and a struct whose name has a B.
// Run:  clang -target arm64e-apple-macos27 -fobjc-arc -framework Foundation tests/objc_unarchive_bool_test.m -o ub;
//       m27aot ub -o ub.x86 --work w;  ./ub.x86 must print tests/objc_unarchive_bool_test.expected
#import <Foundation/Foundation.h>
typedef struct BoxB { BOOL a; int n; BOOL b; } BoxB;
static void put(NSMutableData *d, void (^enc)(NSArchiver *)) {
  enc([[NSArchiver alloc] initForWritingWithMutableData:d]);
}
static void run(const char *what, void (^enc)(NSArchiver *), BOOL (^dec)(NSUnarchiver *)) {
  @autoreleasepool {
    NSMutableData *d = [NSMutableData data];
    put(d, enc);
    @try {
      NSUnarchiver *u = [[NSUnarchiver alloc] initForReadingWithData:d];
      printf("%-14s %s\n", what, dec(u) ? "ok" : "WRONG");
    } @catch (NSException *e) {
      printf("%-14s %s\n", what, e.reason.UTF8String);
    }
    fflush(stdout);
  }
}
int main(void) {
#define ENC ^(NSArchiver *a)
#define DEC ^BOOL(NSUnarchiver *u)
  static const signed char yes = 1, three[3] = {1, 0, 1};
  run("value", ENC { [a encodeValueOfObjCType:"c" at:&yes]; },
      DEC { BOOL o = NO; [u decodeValueOfObjCType:@encode(BOOL) at:&o]; return o == YES; });
  run("value, size", ENC { [a encodeValueOfObjCType:"c" at:&yes]; },
      DEC { BOOL o = NO; [u decodeValueOfObjCType:@encode(BOOL) at:&o size:sizeof o]; return o == YES; });
  run("values", ENC { int n = 7; [a encodeValuesOfObjCTypes:"cic", &yes, &n, &yes]; },
      DEC { BOOL o = NO, p = NO; int n = 0; [u decodeValuesOfObjCTypes:"BiB", &o, &n, &p]; return o && p && n == 7; });
  run("array", ENC { [a encodeArrayOfObjCType:"c" count:3 at:three]; },
      DEC { BOOL o[3] = {0}; [u decodeArrayOfObjCType:"B" count:3 at:o]; return o[0] && !o[1] && o[2]; });
  run("struct", ENC { struct BoxB { signed char a; int n; signed char b; } s = {1, 7, 1}; [a encodeValueOfObjCType:@encode(struct BoxB) at:&s]; },
      DEC { BoxB s = {0}; [u decodeValueOfObjCType:@encode(BoxB) at:&s]; return s.a && s.b && s.n == 7; });
  run("its own", ENC { BOOL y = YES; [a encodeValueOfObjCType:@encode(BOOL) at:&y]; },
      DEC { BOOL o = NO; [u decodeValueOfObjCType:@encode(BOOL) at:&o]; return o == YES; });
  run("not a bool", ENC { int n = 7; [a encodeValueOfObjCType:"i" at:&n]; },
      DEC { int n = 0; [u decodeValueOfObjCType:"i" at:&n]; return n == 7; });
  return 0;
}
