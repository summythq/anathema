// SPDX-License-Identifier: MIT
// twin.mm: the calls behind twin.h, on a connection of our own: the driver finds the buffer by its GPU address in the
// connections of this process, so the Vulkan driver takes no part in it.
#import "texture.h"
#include "agpu.h"
#include "anvgpu.h"
#include "twin.h"
#include <IOKit/IOKitLib.h>

static bool gVirtio;
static bool gTwinsOff;     // plist SurfaceTwins false: the connection is there for the busy calls only
static bool gBusyCalls;    // the driver takes ANVGPU_TWIN_BUSY / IDLE (AGPU_TWIN_BUSY / IDLE)
static_assert(sizeof(agpu_surface_twin) == sizeof(anvgpu_surface_twin) && AGPU_TWIN_SET == ANVGPU_TWIN_SET &&
              AGPU_TWIN_CLEAR == ANVGPU_TWIN_CLEAR && AGPU_TWIN_BUSY == ANVGPU_TWIN_BUSY && AGPU_TWIN_IDLE == ANVGPU_TWIN_IDLE && AGPU_TWIN_SHOWN == ANVGPU_TWIN_SHOWN && AGPU_TWIN_IS_SET == ANVGPU_TWIN_IS_SET);

static io_connect_t virtioConn()
{
	io_connect_t c = 0;
	io_service_t s = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching(ANVGPU_SERVICE));
	if (!s) return 0;
	kern_return_t kr = IOServiceOpen(s, mach_task_self(), 0, &c);
	IOObjectRelease(s);
	uint64_t in = ANVGPU_PARAM_SURFACE_TWIN, v = 0;
	uint32_t n = 1;
	if (!kr) kr = IOConnectCallScalarMethod(c, ANVGPU_GETPARAM, &in, 1, &v, &n);
	if (!kr && v) {
		in = ANVGPU_PARAM_SURFACE_BUSY, v = 0, n = 1;
		gBusyCalls = !IOConnectCallScalarMethod(c, ANVGPU_GETPARAM, &in, 1, &v, &n) && v >= 2;   // (1: unnumbered)
		return c;
	}
	anaLog("surface twins: not with this virtio-gpu driver (0x%x)", kr);
	if (c) IOServiceClose(c);
	return 0;
}

static io_connect_t twinConn()
{
	static io_connect_t conn;
	static dispatch_once_t once;
	dispatch_once(&once, ^{
		if (strcmp(getprogname(), "WindowServer")) return;
		NSDictionary *pl = [NSDictionary dictionaryWithContentsOfFile:@"/Library/Preferences/net.summyt.anathema.metal.plist"];
		if ([pl[@"SurfaceTwins"] isKindOfClass:[NSNumber class]] && ![pl[@"SurfaceTwins"] boolValue]) {
			anaLog("surface twins: switched off");
			gTwinsOff = true;
		}
		NSMutableDictionary *m = CFBridgingRelease(IOServiceMatching("IOService"));
		m[@kIOPropertyMatchKey] = @{@AGPU_SERVICE_PROPERTY : @(AGPU_ABI_MAJOR)};
		io_service_t s = IOServiceGetMatchingService(kIOMainPortDefault, (CFDictionaryRef)CFBridgingRetain(m));
		io_connect_t c = 0;
		if (!s) {
			conn = virtioConn();
			gVirtio = conn != 0;
			if (conn) anaLog("surface twins: the virtio-gpu driver takes them");
			return;
		}
		kern_return_t kr = IOServiceOpen(s, mach_task_self(), AGPU_CLIENT_TYPE, &c);
		IOObjectRelease(s);
		uint64_t in = AGPU_PARAM_ABI_VERSION, v = 0;
		uint32_t n = 1;
		if (!kr) kr = IOConnectCallScalarMethod(c, AGPU_GETPARAM, &in, 1, &v, &n);
		if (kr || (v & 0xffff) < 3) {
			anaLog("surface twins: not with this driver (0x%x, interface %llu.%llu)", kr, v >> 16, v & 0xffff);
			if (c) IOServiceClose(c);
			return;
		}
		anaLog("surface twins: the driver takes them");
		gBusyCalls = (v & 0xffff) >= 4;   // 1.4: AGPU_TWIN_BUSY / IDLE
		conn = c;
	});
	return conn;
}

static uint32_t call(uint32_t op, uint32_t sid, uint64_t va, uint64_t size, uint32_t pitch)
{
	io_connect_t c = twinConn();
	if (!c) return 0;
	struct agpu_surface_twin t = {sid, op, va, size, pitch, 0};
	uint64_t state = 0;
	uint32_t n = 1;
	kern_return_t kr = IOConnectCallMethod(c, gVirtio ? (uint32_t)ANVGPU_SURFACE_TWIN : (uint32_t)AGPU_SURFACE_TWIN, nullptr, 0, &t, sizeof t, &state, &n, nullptr, nullptr);
	static int said;
	if (kr && said++ < 4) anaLog("surface twins: op %u for surface %u -> 0x%x", op, sid, kr);
	return kr ? 0 : (uint32_t)state;
}

bool anaTwinUsable() { return twinConn() != 0 && !gTwinsOff; }
bool anaTwinMapped() { return anaTwinUsable() && gVirtio; }
uint32_t anaTwinState(uint32_t sid) { return call(AGPU_TWIN_QUERY, sid, 0, 0, 0); }
uint32_t anaTwinSet(uint32_t sid, uint64_t va, uint64_t size, uint32_t pitch) { return call(AGPU_TWIN_SET, sid, va, size, pitch); }
void anaTwinClear(uint32_t sid) { call(AGPU_TWIN_CLEAR, sid, 0, 0, 0); }

bool anaSurfaceBusyUsable()
{
	static const bool on = [] {
		NSDictionary *pl = [NSDictionary dictionaryWithContentsOfFile:@"/Library/Preferences/net.summyt.anathema.metal.plist"];
		const bool off = [pl[@"ScheduledAtSubmit"] isKindOfClass:[NSNumber class]] && ![pl[@"ScheduledAtSubmit"] boolValue];
		const bool can = twinConn() && gBusyCalls;
		if (twinConn())
			anaLog("command buffers that draw display surfaces: \"scheduled\" %s", can && !off ? "at submission, the display driver waits for them"
			       : off ? "once their GPU work is done (plist ScheduledAtSubmit)" : "once their GPU work is done (the driver cannot wait for them)");
		return can && !off;
	}();
	return on;
}

bool anaSurfaceBusy(uint32_t sid, uint64_t seq, bool start)
{
	io_connect_t c = twinConn();
	if (!c || !sid || !seq) return false;
	struct agpu_surface_twin t = {sid, start ? (uint32_t)ANVGPU_TWIN_BUSY : (uint32_t)ANVGPU_TWIN_IDLE, seq, 0, 0, 0};
	uint64_t state = 0;
	uint32_t n = 1;
	kern_return_t kr = IOConnectCallMethod(c, gVirtio ? (uint32_t)ANVGPU_SURFACE_TWIN : (uint32_t)AGPU_SURFACE_TWIN, nullptr, 0, &t, sizeof t, &state, &n, nullptr, nullptr);
	static int said;
	if (kr && said++ < 4) anaLog("display surface %u: %s -> 0x%x", sid, start ? "busy" : "idle", kr);
	return !kr;
}
