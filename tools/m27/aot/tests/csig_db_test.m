// Struct-by-value C calls (signatures from src/csig_db.rs). Build:
// clang -arch arm64 -O2 tests/csig_db_test.m -framework Foundation -framework AVFoundation
//   -framework MapKit -framework CoreText -framework CoreMedia
#import <Foundation/Foundation.h>
#import <AVFoundation/AVFoundation.h>
#import <MapKit/MapKit.h>
#import <CoreText/CoreText.h>
#include <stdlib.h>

int main(int argc, char **argv) {
  CFStringRef s = CFSTR("hello wonderful world");
  CFRange r = CFStringFind(s, CFSTR("wonder"), 0);
  printf("1 %ld %ld\n", (long)r.location, (long)r.length);
  CFRange c = CFStringGetRangeOfComposedCharactersAtIndex(CFSTR("aéz"), 1);
  printf("2 %ld %ld\n", (long)c.location, (long)c.length);
  CFArrayRef a = (__bridge CFArrayRef) @[ @1, @2, @3, @4 ];
  printf("3 %d %d\n", CFArrayContainsValue(a, CFRangeMake(1, 2), (__bridge void *)@3),
         CFArrayContainsValue(a, CFRangeMake(0, 2), (__bridge void *)@4));
  CFTimeZoneRef tz = CFTimeZoneCreateWithTimeIntervalFromGMT(NULL, 0);
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
  CFGregorianDate g = CFAbsoluteTimeGetGregorianDate(86400.0 * 400 + 3725.5, tz);
  printf("4 %d-%d-%d %d:%d:%.1f\n", (int)g.year, g.month, g.day, g.hour, g.minute, g.second);
  CFGregorianUnits u = {1, 2, 3, 4, 5, 6.5};
  printf("5 %.1f\n", CFAbsoluteTimeAddGregorianUnits(1000.0 * argc, tz, u));
  CGRect fit = AVMakeRectWithAspectRatioInsideRect(CGSizeMake(16, 9), CGRectMake(10, 20, 300, 300));
  printf("6 %.2f %.2f %.2f %.2f\n", fit.origin.x, fit.origin.y, fit.size.width, fit.size.height);
  MKMapRect m = MKMapRectUnion(MKMapRectMake(1, 2, 3, 4), MKMapRectMake(10, 20, 5, 5));
  printf("7 %.1f %.1f %.1f %.1f\n", m.origin.x, m.origin.y, m.size.width, m.size.height);
  CMTimeRange from = CMTimeRangeMake(CMTimeMake(0, 1), CMTimeMake(10, 1));
  CMTimeRange to = CMTimeRangeMake(CMTimeMake(100, 1), CMTimeMake(20, 1));
  CMTime t = CMTimeMapTimeFromRangeToRange(CMTimeMake(5 * argc, 1), from, to);
  printf("8 %lld/%d\n", t.value, t.timescale);
  ldiv_t d = ldiv(1000003L * argc, 7);
  printf("9 %ld %ld\n", d.quot, d.rem);
  CFUUIDRef uu = CFUUIDCreateFromString(NULL, CFSTR("01234567-89AB-CDEF-0123-456789ABCDEF"));
  CFUUIDBytes b = CFUUIDGetUUIDBytes(uu);
  printf("10 %02x %02x %02x\n", b.byte0, b.byte7, b.byte15);
  CFAttributedStringRef as = CFAttributedStringCreate(NULL, s, NULL);
  CTLineRef line = CTLineCreateWithAttributedString(as);
  CFRange lr = CTLineGetStringRange(line);
  printf("11 %ld %ld\n", (long)lr.location, (long)lr.length);
  MKCoordinateRegion reg = MKCoordinateRegionMakeWithDistance(CLLocationCoordinate2DMake(40, -74), 1000, 2000);
  printf("12 %.4f %.4f %.5f %.5f\n", reg.center.latitude, reg.center.longitude, reg.span.latitudeDelta, reg.span.longitudeDelta);
  return 0;
}
