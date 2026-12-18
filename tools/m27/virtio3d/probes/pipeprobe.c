// pipeprobe: drives the accelerator's display pipe directly through IOAccelerator.framework, as CoreDisplay or
// IOPresentment would (create, capabilities, VBL callbacks, plane-0 IOSurface transactions, gamma, plane empty,
// negative cases), and prints what each step returns and how long it takes. Written from the interface notes in
// gpu-cleanroom/spec/06 (function names, arguments, selectors); the functions are looked up at run time. MIT.
//   pipeprobe [FRAMES [VBL]]   (default 120 transactions; VBL 0 skips the VBL callbacks; as root, with nothing else
//                              owning the pipe: WindowServer takes it, so a machine without a desktop)
//   build: clang -target x86_64-apple-macos13 -isysroot SDK -fuse-ld=lld pipeprobe.c -framework IOKit \
//          -framework IOSurface -framework CoreFoundation -o pipeprobe
#include "AnathemaVirtGPU.h"
#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/IOKitLib.h>
#include <IOSurface/IOSurface.h>
#include <dlfcn.h>
#include <mach/mach.h>
#include <mach/mach_time.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

typedef CFTypeRef Pipe;
typedef void (*VBLCallback)(void *refcon, uint64_t v1, uint64_t v2);
static Pipe (*pCreate)(io_service_t, uint32_t);
static void (*pRelease)(Pipe);
static CFTypeRef (*pCopyCaps)(Pipe);
static IOReturn (*pSetVBLPort)(Pipe, IONotificationPortRef);
static IOReturn (*pRequestVBL)(Pipe, VBLCallback, void *);   // (pipe, callback, refcon): spec 06 as corrected
static IOReturn (*pBegin)(Pipe, uint32_t *);
static IOReturn (*pSetPlane)(Pipe, uint32_t, IOSurfaceRef, IOSurfaceRef, uint32_t, double, double, double, double);
static IOReturn (*pSetEmpty)(Pipe, uint32_t);
static IOReturn (*pEnd)(Pipe);
static IOReturn (*pWait)(Pipe, uint32_t, uint32_t, double);
static IOReturn (*pPreGamma)(Pipe, const float *, const float *, const float *, size_t, float, float);
static IOReturn (*pPostGamma)(Pipe, const float *, const float *, const float *, size_t, float, float);

static double now_ms(void)
{
	static mach_timebase_info_data_t tb;
	if (!tb.denom) mach_timebase_info(&tb);
	return (double)mach_absolute_time() * tb.numer / tb.denom / 1e6;
}

static int vblCount;
static uint64_t vblV1[16], vblV2[16];
static double vblAt[16];
static uintptr_t vblRefcon[16];
static void onVBL(void *refcon, uint64_t v1, uint64_t v2)
{
	if (vblCount < 16) vblRefcon[vblCount] = (uintptr_t)refcon;
	if (vblCount < 16) { vblV1[vblCount] = v1; vblV2[vblCount] = v2; vblAt[vblCount] = now_ms(); }
	vblCount++;
	CFRunLoopStop(CFRunLoopGetCurrent());
}

static IOSurfaceRef surface(int w, int h)
{
	int bpe = 4, fmt = 'BGRA';
	CFMutableDictionaryRef d = CFDictionaryCreateMutable(NULL, 0, &kCFTypeDictionaryKeyCallBacks,
	                                                     &kCFTypeDictionaryValueCallBacks);
	CFNumberRef nw = CFNumberCreate(NULL, kCFNumberIntType, &w), nh = CFNumberCreate(NULL, kCFNumberIntType, &h),
	            nb = CFNumberCreate(NULL, kCFNumberIntType, &bpe), nf = CFNumberCreate(NULL, kCFNumberIntType, &fmt);
	CFDictionarySetValue(d, kIOSurfaceWidth, nw);
	CFDictionarySetValue(d, kIOSurfaceHeight, nh);
	CFDictionarySetValue(d, kIOSurfaceBytesPerElement, nb);
	CFDictionarySetValue(d, kIOSurfacePixelFormat, nf);
	IOSurfaceRef s = IOSurfaceCreate(d);
	CFRelease(nw); CFRelease(nh); CFRelease(nb); CFRelease(nf); CFRelease(d);
	return s;
}

// frame n: vertical bars whose position moves with n, so consecutive frames differ
// BLOB=1: the surfaces are made over host3d blobs of a Venus context (IOSurfaceAddress on the blob's mapping, as
// Mesa's WSI does), so the display pipe can scan the blob out instead of copying (zero copy, route (a))
static io_connect_t gVG;
static IOSurfaceRef blobSurface(int w, int h)
{
	if (!gVG) {
		struct anvgpu_ctx_param p[2] = {{ANVGPU_CTX_CAPSET_ID, ANVGPU_CAPSET_VENUS}, {ANVGPU_CTX_NUM_RINGS, 64}};
		if (anvgpu_open(&gVG) || anvgpu_context_init(gVG, p, 2)) { printf("blob: no Venus context\n"); return NULL; }
	}
	int stride = (w * 4 + 255) & ~255;
	uint64_t size = ((uint64_t)stride * h + 65535) & ~65535ull;
	struct anvgpu_create_blob b = {ANVGPU_BLOB_MEM_HOST3D, ANVGPU_BLOB_FLAG_MAPPABLE, size, 0, 0, 0, 0};
	struct anvgpu_create_blob_out o = {0};
	uint64_t addr = 0, len = 0;
	kern_return_t kr = anvgpu_create_blob(gVG, &b, &o);
	if (!kr) {
		void *m = anvgpu_map(gVG, o.handle, &len);
		addr = (uint64_t)(uintptr_t)m;
		if (!m) kr = KERN_FAILURE;
	}
	if (kr) { printf("blob: create/map 0x%x\n", kr); return NULL; }
	long long v[] = {w, h, 4, stride, 'BGRA', (long long)size, (long long)addr};
	const char *k[] = {"IOSurfaceWidth", "IOSurfaceHeight", "IOSurfaceBytesPerElement", "IOSurfaceBytesPerRow",
	                   "IOSurfacePixelFormat", "IOSurfaceAllocSize", "IOSurfaceAddress"};
	CFMutableDictionaryRef d = CFDictionaryCreateMutable(NULL, 0, &kCFTypeDictionaryKeyCallBacks,
	                                                     &kCFTypeDictionaryValueCallBacks);
	for (int i = 0; i < 7; i++) {
		CFStringRef key = CFStringCreateWithCString(NULL, k[i], kCFStringEncodingUTF8);
		CFNumberRef n = CFNumberCreate(NULL, kCFNumberLongLongType, &v[i]);
		CFDictionarySetValue(d, key, n);
		CFRelease(key); CFRelease(n);
	}
	IOSurfaceRef s = IOSurfaceCreate(d);
	CFRelease(d);
	printf("blob: resource %u handle %u, %llu bytes mapped at 0x%llx, surface %u\n", o.res_id, o.handle,
	       (unsigned long long)len, (unsigned long long)addr, s ? IOSurfaceGetID(s) : 0);
	return s;
}

// the frame's number as the colour of its bars, so a screenshot says which frame it is: red the high byte, green the
// low byte, blue 0xc0 (nothing else in the pattern has that blue)
static uint32_t frameTint(int n) { return 0xff0000c0u | (uint32_t)(n & 0xffff) << 8; }

static void paint(IOSurfaceRef s, int n, uint32_t tint)
{
	IOSurfaceLock(s, 0, NULL);
	uint8_t *base = IOSurfaceGetBaseAddress(s);
	size_t bpr = IOSurfaceGetBytesPerRow(s), w = IOSurfaceGetWidth(s), h = IOSurfaceGetHeight(s);
	for (size_t y = 0; y < h; y++) {
		uint32_t *row = (uint32_t *)(base + y * bpr);
		for (size_t x = 0; x < w; x++)
			row[x] = ((x + (size_t)n * 8) / 64) & 1 ? tint : 0xff202020u ^ (uint32_t)((y * 255 / h) << 8);
	}
	IOSurfaceUnlock(s, 0, NULL);
}

#define LOOK(var, name) do { *(void **)&var = dlsym(fw, name); if (!var) printf("missing %s\n", name); } while (0)

int main(int argc, char **argv)
{
	int frames = argc > 1 ? atoi(argv[1]) : 120;
	const int vbl = argc > 2 ? atoi(argv[2]) : 1;     // 0: skip the VBL part
	setvbuf(stdout, NULL, _IONBF, 0);
	void *fw = dlopen("/System/Library/PrivateFrameworks/IOAccelerator.framework/IOAccelerator", RTLD_NOW);
	if (!fw) { printf("pipeprobe: no IOAccelerator.framework: %s\n", dlerror()); return 1; }
	LOOK(pCreate, "IOAccelDisplayPipeCreate"); LOOK(pRelease, "IOAccelDisplayPipeRelease");
	LOOK(pCopyCaps, "IOAccelDisplayPipeCopyCapabilities");
	LOOK(pSetVBLPort, "IOAccelDisplayPipeCreateSetVBLNotifyPort");
	LOOK(pRequestVBL, "IOAccelDisplayPipeRequestVBLNotifyCallback");
	LOOK(pBegin, "IOAccelDisplayPipeTransactionBegin"); LOOK(pSetPlane, "IOAccelDisplayPipeTransactionSetPlaneIOSurface");
	LOOK(pSetEmpty, "IOAccelDisplayPipeTransactionSetPlaneEmpty"); LOOK(pEnd, "IOAccelDisplayPipeTransactionEnd");
	LOOK(pWait, "IOAccelDisplayPipeTransactionWait");
	LOOK(pPreGamma, "IOAccelDisplayPipeTransactionSetPipePreGammaTable");
	LOOK(pPostGamma, "IOAccelDisplayPipeTransactionSetPipePostGammaTable");
	if (!pCreate || !pBegin || !pSetPlane || !pEnd || !pWait || !pRelease) return 1;

	// OPENFB=1: on a machine without WindowServer, open the framebuffer as its server first (what WindowServer
	// does), so IOFramebuffer sets itself up and the accelerator can see a mode announced (spec 07)
	io_connect_t fbc = 0;
	if (getenv("OPENFB")) {
		io_service_t fbs = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("IOFramebuffer"));
		kern_return_t kr = fbs ? IOServiceOpen(fbs, mach_task_self(), 0, &fbc) : KERN_FAILURE;
		printf("0. framebuffer server connection: 0x%x; waiting 5 s\n", kr);
		sleep(5);
	}
	io_service_t accel = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("IOAccelerator"));
	if (!accel) { printf("pipeprobe: no IOAccelerator\n"); return 1; }
	io_name_t cls = "";
	IOObjectGetClass(accel, cls);
	Pipe pipe = pCreate(accel, 0);
	printf("1. create on %s, framebuffer 0: %p\n", cls, pipe);
	if (!pipe) {
		// what the kernel answers to the create call itself (type 4, selector 0: framebuffer index in, ID out)
		io_connect_t c = 0;
		kern_return_t kr = IOServiceOpen(accel, mach_task_self(), 4, &c);
		printf("   raw: open type 4: 0x%x\n", kr);
		for (uint64_t idx = 0; !kr && idx < 3; idx++) {
			uint64_t out = 0;
			uint32_t n = 1;
			kern_return_t r = IOConnectCallMethod(c, 0, &idx, 1, NULL, 0, &out, &n, NULL, NULL);
			printf("   raw: selector 0 (framebuffer %llu): 0x%x, %u out, id 0x%llx\n", (unsigned long long)idx, r, n,
			       (unsigned long long)out);
		}
		if (c) IOServiceClose(c);
		return 1;
	}

	if (pCopyCaps) {
		CFTypeRef caps = pCopyCaps(pipe);
		printf("2. capabilities: %s\n", caps ? "" : "none");
		if (caps) { CFShow(caps); CFRelease(caps); }
	}

	if (vbl && pSetVBLPort && pRequestVBL) {
		IONotificationPortRef port = IONotificationPortCreate(kIOMainPortDefault);
		CFRunLoopAddSource(CFRunLoopGetCurrent(), IONotificationPortGetRunLoopSource(port), kCFRunLoopDefaultMode);
		IOReturn r = pSetVBLPort(pipe, port);
		printf("3. VBL notify port: 0x%x\n", r);
		double t0 = now_ms();
		for (int i = 0; i < 10; i++) {
			int before = vblCount;
			double a = now_ms();
			r = pRequestVBL(pipe, onVBL, (void *)(uintptr_t)(0x1000 + i));
			if (r) { printf("   request %d: 0x%x\n", i, r); break; }
			if (i == 0) printf("   second request without draining: 0x%x (want 0xe00002d5)\n", pRequestVBL(pipe, onVBL, NULL));
			CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.2, true);
			if (vblCount == before) { printf("   request %d: no callback in 200 ms\n", i); break; }
			if (i < 16) printf("   VBL %d after %.2f ms: refcon 0x%lx (want 0x%x), time %llu, next %llu (+%.2f ms)\n", i,
			                   vblAt[i] - a, (unsigned long)vblRefcon[i], 0x1000 + i, (unsigned long long)vblV1[i],
			                   (unsigned long long)vblV2[i], (double)(vblV2[i] - vblV1[i]) / 1e6);
		}
		printf("   %d VBL callbacks in %.1f ms\n", vblCount, now_ms() - t0);
	}

	int w = 1920, h = 1080;
	int blob = getenv("BLOB") != NULL;
	IOSurfaceRef s[2] = {blob ? blobSurface(w, h) : surface(w, h), blob ? blobSurface(w, h) : surface(w, h)};
	if (!s[0] || !s[1]) { printf("pipeprobe: no IOSurfaces\n"); return 1; }
	// STROBE=1: three surfaces in turn, one with a picture and two black, never painted again (the pattern behind a
	// Dock that flashed: one buffer in three had it). LATE=1: every frame is painted again once its transaction has
	// completed. Both are for the pipe's own log (boot-arg anapipelog=1).
	int strobe = getenv("STROBE") != NULL, late = getenv("LATE") != NULL;
	IOSurfaceRef three[3] = {s[0], s[1], strobe ? surface(w, h) : NULL};
	if (strobe) paint(three[2], 1, frameTint(1));
	// the second argument of Wait: 1 waits until the frame is done; 0 (this probe's value at first) comes back before
	// that: a copied frame, about 5 ms of work, "waited" 0.5 ms. Numbers taken with 0 are not times to completion.
	uint32_t waitKind = getenv("WAIT") ? (uint32_t)atoi(getenv("WAIT")) : 1;
	double total = 0, worst = 0;
	int bad = 0;
	// where in the frame each waited transaction completes, against the VBL grid from step 3 (VBL "time" and the
	// mach clock are both nanoseconds on x86): completions held for the next VBL cluster at one phase
	uint64_t vblRef = vblCount ? vblV1[vblCount - 1] : 0, vblPer = vblCount ? vblV2[vblCount - 1] - vblV1[vblCount - 1] : 0;
	int phase[20] = {0};
	for (int n = 0; n < frames; n++) {
		IOSurfaceRef cur = strobe ? three[n % 3] : s[n & 1];
		if (!strobe) paint(cur, n, frameTint(n + 1));
		double a = now_ms();
		uint32_t id = 0;
		IOReturn rb = pBegin(pipe, &id);
		IOReturn rs = pSetPlane(pipe, 0, cur, NULL, 0, 0, 0, w, h);
		IOReturn re = pEnd(pipe);
		IOReturn rw = pWait(pipe, id, waitKind, 1.0);
		double dt = now_ms() - a;
		if (vblPer > 1000000 && vblPer < 60000000) {
			mach_timebase_info_data_t tb;
			mach_timebase_info(&tb);
			uint64_t t = mach_absolute_time() * tb.numer / tb.denom;
			int ms = t > vblRef ? (int)((t - vblRef) % vblPer / 1000000) : 0;
			phase[ms < 19 ? ms : 19]++;
		}
		if (late) paint(cur, n + 3, frameTint(n + 1));
		total += dt;
		if (dt > worst) worst = dt;
		if (rb || rs || re || rw) bad++;
		if (n < 3 || ((rb || rs || re || rw) && bad < 5))
			printf("5. frame %d: transaction %u: begin 0x%x set 0x%x end 0x%x wait 0x%x, %.2f ms\n", n, id, rb, rs, re,
			       rw, dt);
	}
	printf("5/6. %d transactions (two surfaces in turn): %.2f ms each, worst %.2f ms, %d with errors, %.1f per second\n",
	       frames, total / frames, worst, bad, frames * 1000.0 / total);
	if (vblPer) {
		printf("   completion phase in the frame (VBL period %.2f ms), ms after the tick: count\n  ", vblPer / 1e6);
		for (int i = 0; i < 20; i++)
			if (phase[i]) printf(" %d:%d", i, phase[i]);
		printf("\n");
	}

	if (pPreGamma && pPostGamma) {
		float ramp[256];
		for (int i = 0; i < 256; i++) ramp[i] = i / 255.0f;
		uint32_t id = 0;
		pBegin(pipe, &id);
		IOReturn r1 = pPreGamma(pipe, ramp, ramp, ramp, 256, 1.0f, 0.0f);
		IOReturn r2 = pPostGamma(pipe, ramp, ramp, ramp, 256, 1.0f, 0.0f);
		IOReturn r3 = pEnd(pipe);
		printf("7. identity gamma: pre 0x%x post 0x%x end 0x%x\n", r1, r2, r3);
	}
	if (pSetEmpty) {
		uint32_t id = 0;
		pBegin(pipe, &id);
		IOReturn r1 = pSetEmpty(pipe, 0), r2 = pEnd(pipe), r3 = pWait(pipe, id, waitKind, 1.0);
		printf("8. plane 0 empty: set 0x%x end 0x%x wait 0x%x\n", r1, r2, r3);
		printf("9. plane 2: 0x%x (want 0xe00002c2); wait with -1 s: 0x%x (want 0xe00002c2)\n",
		       pSetEmpty(pipe, 2), pWait(pipe, id, 0, -1.0));
	}
	// last: the pattern stays up for a screenshot
	paint(s[0], 0, frameTint(frames + 1));
	uint32_t id = 0;
	pBegin(pipe, &id);
	pSetPlane(pipe, 0, s[0], NULL, 0, 0, 0, w, h);
	IOReturn fe = pEnd(pipe), fw2 = pWait(pipe, id, waitKind, 1.0);
	printf("final pattern (frame %d in the bars' colour): end 0x%x wait 0x%x\n", frames + 1, fe, fw2);
	// HOLD=seconds: the pipe stays open with the last pattern up (is the last flip really what the host shows?)
	if (getenv("HOLD")) { printf("holding %s s\n", getenv("HOLD")); fflush(stdout); sleep(atoi(getenv("HOLD"))); }
	CFRelease(s[0]);
	CFRelease(s[1]);
	pRelease(pipe);
	if (fbc) IOServiceClose(fbc);
	return 0;
}
