// iopprobe: build IOPresentment's capabilities for the framebuffer the way CoreDisplay does and print them,
// with the return code of IOPresentmentCapabilitiesStructureFromDictionary (MALFORMED tells nothing by itself)
#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/IOKitLib.h>
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "cfvas.h"

typedef void *(*create_fn)(uint64_t, uint64_t);
typedef CFDictionaryRef (*copycaps_fn)(void *);
typedef int (*fromdict_fn)(void *, CFDictionaryRef, void *);


static CFNumberRef num(long long v) { return CFNumberCreate(NULL, kCFNumberLongLongType, &v); }
static void setn(CFMutableDictionaryRef d, const char *k, long long v) {
	CFStringRef ks = CFStringCreateWithCString(NULL, k, kCFStringEncodingUTF8);
	CFNumberRef n = num(v); CFDictionarySetValue(d, ks, n); CFRelease(n); CFRelease(ks);
}
static CFTypeRef get(CFDictionaryRef d, const char *k) {
	CFStringRef ks = CFStringCreateWithCString(NULL, k, kCFStringEncodingUTF8);
	CFTypeRef v = CFDictionaryGetValue(d, ks); CFRelease(ks); return v;
}
static void setv(CFMutableDictionaryRef d, const char *k, CFTypeRef v) {
	CFStringRef ks = CFStringCreateWithCString(NULL, k, kCFStringEncodingUTF8);
	CFDictionarySetValue(d, ks, v); CFRelease(ks);
}
static CFMutableDictionaryRef md(void) { return CFDictionaryCreateMutable(NULL, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks); }

int main(void) {
	void *h = dlopen("/System/Library/PrivateFrameworks/IOPresentment.framework/IOPresentment", RTLD_NOW);
	if (!h) { printf("iopprobe: dlopen %s\n", dlerror()); return 1; }
	create_fn create = (create_fn)dlsym(h, "IOPresentmentCreateForRegistryID");
	copycaps_fn copycaps = (copycaps_fn)dlsym(h, "IOPresentmentCopyCapabilities");
	fromdict_fn fromdict = (fromdict_fn)dlsym(h, "IOPresentmentCapabilitiesStructureFromDictionary");
	{
		long slide = (long)(uintptr_t)dlsym(h, "IOPresentmentCreateForRegistryID") - 0x7ffd115b0ab7L;
		printf("iopprobe: slide %#lx\n", slide);
		for (unsigned i = 0; i < sizeof CFVAS / sizeof CFVAS[0]; i++) {
			CFStringRef cs = (CFStringRef)(uintptr_t)(CFVAS[i] + slide);
			const char *c = CFStringGetCStringPtr(cs, kCFStringEncodingUTF8);
			char tmp[256];
			if (!c && CFStringGetCString(cs, tmp, sizeof tmp, kCFStringEncodingUTF8)) c = tmp;
			(void)c;
		}
	}
	io_service_t fb = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("IOFramebuffer"));
	uint64_t id = 0;
	IORegistryEntryGetRegistryEntryID(fb, &id);
	printf("iopprobe: framebuffer id 0x%llx\n", id);
	void *p = NULL;
	for (int a = -2; a <= 2 && !p; a++) for (int b = -2; b <= 2 && !p; b++) {
		if (a == b) continue;
		p = create(id + a, id + b);
		printf("iopprobe: create(0x%llx, 0x%llx) -> %p\n", id + a, id + b, p);
	}
	for (int once = 0; once < 1 && p; once++) {
		CFDictionaryRef caps = copycaps(p);
		printf("iopprobe: caps %p\n", caps);
		if (!caps) continue;
		CFStringRef desc = CFCopyDescription(caps);
		char *buf = malloc(1 << 20);
		if (desc && CFStringGetCString(desc, buf, 1 << 20, kCFStringEncodingUTF8)) {
			for (char *line = strtok(buf, "\n"); line; line = strtok(NULL, "\n")) printf("iopprobe| %s\n", line);
		}
		void *st = calloc(1, 1 << 20);
		int r = fromdict(p, caps, st);
		printf("iopprobe: StructureFromDictionary -> 0x%x\n", r);
		CFMutableDictionaryRef m = (CFMutableDictionaryRef)CFPropertyListCreateDeepCopy(NULL, caps, kCFPropertyListMutableContainersAndLeaves);
		CFMutableDictionaryRef dev = (CFMutableDictionaryRef)CFArrayGetValueAtIndex(get(m, "DeviceArray"), 0);
		for (int step = 1; step <= 6; step++) {
			if (step == 1) {
				CFMutableDictionaryRef ib = md();
				setn(ib, "Flags", 1); setn(ib, "ActivationLatency", 0); setn(ib, "DeactivationLatency", 0);
				setn(ib, "MaxWidth", 1024); setn(ib, "MaxHeight", 768); setn(ib, "PixelFormats", 1LL << 32);
				setv(m, "InlineBufferDictionary", ib);
			}
			if (step == 2) {
				CFMutableDictionaryRef c = (CFMutableDictionaryRef)CFArrayGetValueAtIndex(get(dev, "CursorArray"), 0);
				CFMutableDictionaryRef in = md();
				setn(in, "MaxWidth", 64); setn(in, "MaxHeight", 64); setn(in, "Width", 64); setn(in, "Height", 64);
				setv(c, "CursorInputSize", in);
				CFMutableDictionaryRef sl = md();
				setn(sl, "CursorDownWidth", 64); setn(sl, "CursorDownHeight", 64); setn(sl, "CursorUpWidth", 64); setn(sl, "CursorUpHeight", 64);
				setv(c, "CursorScalingLimits", sl);
				setn(c, "Width", 64); setn(c, "Height", 64); setn(c, "MaxWidth", 64); setn(c, "MaxHeight", 64);
				setn(c, "PixelFormats", 1LL << 32); setn(c, "CursorMaximumFrames", 1);
			}
			if (step == 3) {
				CFMutableDictionaryRef pl = (CFMutableDictionaryRef)CFArrayGetValueAtIndex(get(dev, "PlaneArray"), 0);
				setn(pl, "ClosedCaptionRegions", 0); setn(pl, "Width", 1024); setn(pl, "Height", 768);
			}
			if (step == 4) {
				CFMutableDictionaryRef pl = (CFMutableDictionaryRef)CFArrayGetValueAtIndex(get(dev, "PlaneArray"), 0);
				CFMutableDictionaryRef sc = (CFMutableDictionaryRef)get(pl, "PlaneScalerDictionary");
				CFMutableDictionaryRef up = (CFMutableDictionaryRef)CFArrayGetValueAtIndex(get(sc, "SourceUpScalingArray"), 0);
				CFMutableDictionaryRef best = (CFMutableDictionaryRef)get(up, "BestDictionary");
				CFMutableDictionaryRef co = md();
				const char *ks[] = {"HTaps", "HPhases", "HTableSize", "VTaps", "VPhases", "VTableSize"};
				for (int i = 0; i < 6; i++) setn(co, ks[i], 0);
				setv(best, "CoefficientDictionary", co);
				setv(up, "WorstDictionary", best);
			}
			if (step == 5) {
				CFMutableDictionaryRef pl = (CFMutableDictionaryRef)CFArrayGetValueAtIndex(get(dev, "PlaneArray"), 0);
				CFMutableDictionaryRef sc = (CFMutableDictionaryRef)get(pl, "PlaneScalerDictionary");
				CFMutableArrayRef dn = (CFMutableArrayRef)get(sc, "SourceDownScalingArray");
				CFArrayAppendValue(dn, CFArrayGetValueAtIndex(get(sc, "SourceUpScalingArray"), 0));
			}
			if (step == 6) {
				CFMutableDictionaryRef ep = (CFMutableDictionaryRef)get(m, "EndPointDictionary");
				setn(ep, "HorizontalActive", 1024); setn(ep, "VerticalActive", 768); setn(ep, "LooksLikeWidth", 1024); setn(ep, "LooksLikeHeight", 768);
				setn(ep, "PixelClock", 65000000); setn(ep, "MinPixelClock", 25000000); setn(ep, "MaxPixelClock", 165000000);
			}
			memset(st, 0, 1 << 20);
			r = fromdict(p, m, st);
			printf("iopprobe: step %d -> 0x%x\n", step, r);
		}
		break;
	}
	return 0;
}
