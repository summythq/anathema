// pipectl: NVClean's switches for measuring while the desktop runs (src/kext/kext.h, NVCleanGPU::setProperties). Root only; the next start of macOS forgets them.
//     pipectl hold on|off      WindowServer goes on while the card draws (off: it waits for the card, as before interface 1.4)
//     pipectl queue on|off     the frames' copies on a copy engine of their own
//     pipectl boost 0|1|2      higher clocks while something moves: no, one level, the highest
//     pipectl measure on|off   off: prints where the time went since on
// Several pairs in one call. MIT licence.
#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/IOKitLib.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static void line(const void *v, void *ctx)
{
	char b[1024];
	(void)ctx;
	if (CFGetTypeID(v) == CFStringGetTypeID() && CFStringGetCString(v, b, sizeof b, kCFStringEncodingUTF8)) printf("  %s\n", b);
}
int main(int argc, char **argv)
{
	static const struct { const char *name; CFStringRef key; } k[] = { { "hold", CFSTR("NVCleanHold") }, { "queue", CFSTR("NVCleanCopyQueue") }, { "boost", CFSTR("NVCleanBoost") }, { "measure", CFSTR("NVCleanMeasure") } };
	io_service_t s = IOServiceGetMatchingService(MACH_PORT_NULL, IOServiceMatching("NVCleanGPU"));
	if (!s) { printf("pipectl: no NVClean GPU here\n"); return 2; }
	if (argc < 3 || !(argc & 1)) { printf("usage: pipectl hold|queue|measure on|off, boost 0|1|2\n"); return 1; }
	for (int i = 1; i < argc; i += 2) {
		int at = -1;
		for (int j = 0; j < 4; j++) if (!strcmp(argv[i], k[j].name)) at = j;
		if (at < 0) { printf("pipectl: %s?\n", argv[i]); return 1; }
		const int n = atoi(argv[i + 1]), on = !strcmp(argv[i + 1], "on");
		CFTypeRef v = at == 2 ? (CFTypeRef)CFNumberCreate(NULL, kCFNumberIntType, &n) : CFRetain(on ? kCFBooleanTrue : kCFBooleanFalse);
		const kern_return_t kr = IORegistryEntrySetCFProperty(s, k[at].key, v);
		CFRelease(v);
		if (kr) { printf("pipectl: %s %s: 0x%x\n", argv[i], argv[i + 1], kr); return 3; }
		if (at == 3 && !on) {
			CFTypeRef a = IORegistryEntryCreateCFProperty(s, CFSTR("NVCleanMeasured"), NULL, 0);
			if (a && CFGetTypeID(a) == CFArrayGetTypeID()) CFArrayApplyFunction(a, CFRangeMake(0, CFArrayGetCount(a)), line, NULL);
			if (a) CFRelease(a);
		}
	}
	IOObjectRelease(s);
	return 0;
}
