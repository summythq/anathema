// winlist: print every window WindowServer knows (owner, name, layer, alpha, bounds, onscreen) and the main display state.
#include <CoreGraphics/CoreGraphics.h>
#include <stdio.h>
static void s(CFDictionaryRef d, CFStringRef k, char *b, size_t n) { CFStringRef v = CFDictionaryGetValue(d, k); b[0] = 0; if (v && CFGetTypeID(v) == CFStringGetTypeID()) CFStringGetCString(v, b, n, kCFStringEncodingUTF8); }
static double num(CFDictionaryRef d, CFStringRef k) { CFNumberRef v = CFDictionaryGetValue(d, k); double x = -1; if (v) CFNumberGetValue(v, kCFNumberDoubleType, &x); return x; }
int main(void) {
	CGDirectDisplayID m = CGMainDisplayID();
	printf("display %u active=%d asleep=%d online=%d %zux%zu brightness? captured=%d\n", m, CGDisplayIsActive(m), CGDisplayIsAsleep(m), CGDisplayIsOnline(m), CGDisplayPixelsWide(m), CGDisplayPixelsHigh(m), CGDisplayIsCaptured(m));
	CFDictionaryRef sd = CGSessionCopyCurrentDictionary();
	if (sd) { CFShow(sd); CFRelease(sd); } else printf("no session dictionary\n");
	CFArrayRef a = CGWindowListCopyWindowInfo(kCGWindowListOptionAll, kCGNullWindowID);
	if (!a) { printf("no window list\n"); return 1; }
	printf("%ld windows\n", (long)CFArrayGetCount(a));
	for (CFIndex i = 0; i < CFArrayGetCount(a); i++) {
		CFDictionaryRef d = CFArrayGetValueAtIndex(a, i); char o[128], nm[128]; CGRect r = {0};
		s(d, kCGWindowOwnerName, o, sizeof o); s(d, kCGWindowName, nm, sizeof nm);
		CFDictionaryRef b = CFDictionaryGetValue(d, kCGWindowBounds); if (b) CGRectMakeWithDictionaryRepresentation(b, &r);
		CFBooleanRef on = CFDictionaryGetValue(d, kCGWindowIsOnscreen);
		printf("w %5.0f pid %5.0f layer %6.0f alpha %.2f on %d %4.0f,%4.0f %4.0fx%4.0f %s | %s\n", num(d, kCGWindowNumber), num(d, kCGWindowOwnerPID), num(d, kCGWindowLayer), num(d, kCGWindowAlpha), on == kCFBooleanTrue, r.origin.x, r.origin.y, r.size.width, r.size.height, o, nm);
	}
	return 0;
}
