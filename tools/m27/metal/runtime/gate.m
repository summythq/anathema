// SPDX-License-Identifier: MIT
// gate.m: AnathemaMetal.bundle's only code. Metal loads this bundle into every process that asks for a device once
// the kernel publishes our accelerator (boot-arg anametal=1 or 2). Who gets the device:
//   anametal=1 (normal builds, the "UI gate"): only processes that opt in: ANATHEMA_METAL=1 in their environment, or
//     their name in /Library/Preferences/net.summyt.anathema.metal.plist (array "Processes"); the desktop's own
//     processes (kNever) never get it, whatever they say.
//   anametal=2 (the lite profile only, owner decision 2026-12-16): every process, WindowServer and UI apps included,
//     except those named in the same plist's array "Never" or started with ANATHEMA_METAL=0 (to bisect crashes
//     without a new stick).
//   WindowServer, in both modes: only when the GPU display path is on (gpuDisplayPath below), since 2026-12-16 (owner
//     decision). With a device but a software-composited display it draws window contents beside their frames, with
//     solid black boxes for shadows; without one it is fully in software and draws them right. Apps are not affected.
// Processes that get it load the real implementation (Contents/Frameworks/libanametal.dylib: the translator, LLVM's
// bitcode reader, the Vulkan runtime); everyone else stays as light as before.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <dlfcn.h>
#include <execinfo.h>
#include <os/log.h>
#include <string.h>
#include <IOKit/IOKitLib.h>
#include <objc/message.h>
#include <sys/sysctl.h>
#include <stdlib.h>

@interface _MTLDevice : NSObject <MTLDevice>
@end

@interface AnathemaMetalDevice : _MTLDevice
@end

static os_log_t gateLog(void)
{
	static os_log_t l;
	if (!l) l = os_log_create("net.summyt.anathema", "metal");
	return l;
}

// the desktop's own Metal users: no device for them before T2, whatever the opt-in says
static const char *const kNever[] = {"loginwindow", "SecurityAgent", "Dock", "SystemUIServer",
	"ControlCenter", "NotificationCenter", "Finder", "WallpaperAgent", "coreautha", "universalaccessd",
	"UserNotificationCenter", "CoreServicesUIAgent", "Spotlight", "TextInputMenuAgent", "screencaptureui",
	"AXVisualSupportAgent", "talagentd", "chronod", "WindowManager", NULL};

// the value of the boot-arg anametal (0 when absent)
static int bootMode(void)
{
	static int mode = -1;
	if (mode >= 0)
		return mode;
	char args[1024] = {0};
	size_t n = sizeof args - 1;
	mode = 0;
	if (sysctlbyname("kern.bootargs", args, &n, NULL, 0) == 0)
		for (char *t = strtok(args, " "); t; t = strtok(NULL, " "))
			if (!strncmp(t, "anametal=", 9))
				mode = atoi(t + 9);
	return mode;
}

// Is the GPU display path really on? WindowServer composites the display with Metal only when both hold:
//   - display pipes: AnathemaGA leaves IOAccelDisplayPipeCapabilities in the registry only where it makes pipes
//     (virtio-gpu, anametal >= 1, anaiop >= 1), so this is what the kernel decided, not what a boot-arg asked for;
//   - IOPresentment: CoreDisplay's preferences useIOP and useIOP_onIG are on unless set to NO (gpu-cleanroom spec 02, 05;
//     fix39 sets both to NO). The file is read directly, like ours: cfprefsd may not answer this early.
// Not seen here: a shared cache with fix40's patch, which turns IOPresentment off in code; such images carry fix39 too.
static BOOL gpuDisplayPath(const char **why)
{
	static BOOL on;
	static const char *reason;
	static dispatch_once_t once;
	dispatch_once(&once, ^{
		BOOL pipes = NO;
		io_service_t ga = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("AnathemaGA"));
		if (ga) {
			CFTypeRef c = IORegistryEntryCreateCFProperty(ga, CFSTR("IOAccelDisplayPipeCapabilities"), NULL, 0);
			if (c) {
				id sup = CFGetTypeID(c) == CFDictionaryGetTypeID() ? ((__bridge NSDictionary *)c)[@"DisplayPipeSupported"] : nil;
				pipes = [sup respondsToSelector:@selector(boolValue)] && [sup boolValue];
				CFRelease(c);
			}
			IOObjectRelease(ga);
		}
		if (!pipes) {
			reason = ga ? "GPU display path off: AnathemaGA has no display pipes" : "GPU display path off: no AnathemaGA";
			return;
		}
		NSDictionary *cd = [NSDictionary dictionaryWithContentsOfFile:@"/Library/Preferences/com.apple.CoreDisplay.plist"];
		for (NSString *k in @[@"useIOP", @"useIOP_onIG"]) {
			id v = cd[k];
			if (v && [v respondsToSelector:@selector(boolValue)] && ![v boolValue]) {
				reason = [k isEqualToString:@"useIOP"] ? "GPU display path off: useIOP=NO in com.apple.CoreDisplay"
				                                       : "GPU display path off: useIOP_onIG=NO in com.apple.CoreDisplay";
				return;
			}
		}
		on = YES;
		reason = "GPU display path on: display pipes present, IOPresentment not turned off";
	});
	*why = reason;
	return on;
}

static BOOL optedIn(const char **why)
{
	const char *me = getprogname();
	BOOL ws = !strcmp(me, "WindowServer");
	if (ws && !gpuDisplayPath(why))
		return NO;
	const char *e = getenv("ANATHEMA_METAL");
	NSDictionary *d = [NSDictionary dictionaryWithContentsOfFile:@"/Library/Preferences/net.summyt.anathema.metal.plist"];
	if (bootMode() == 2) { // lite: no UI gate
		NSArray *never = [d[@"Never"] isKindOfClass:[NSArray class]] ? d[@"Never"] : nil;
		if ([never containsObject:@(me)]) {
			*why = "anametal=2, listed under Never in net.summyt.anathema.metal.plist";
			return NO;
		}
		if (e && !strcmp(e, "0")) {
			*why = "anametal=2, ANATHEMA_METAL=0";
			return NO;
		}
		if (!ws) *why = "anametal=2 (no UI gate)"; // WindowServer: gpuDisplayPath's reason
		return YES;
	}
	if (ws)
		return YES; // the display is composited on the GPU: it needs the device whatever the UI gate says
	for (int i = 0; kNever[i]; i++)
		if (!strcmp(me, kNever[i])) {
			*why = "desktop process";
			return NO;
		}
	if (e && !strcmp(e, "1")) {
		*why = "ANATHEMA_METAL=1";
		return YES;
	}
	NSArray *procs = [d[@"Processes"] isKindOfClass:[NSArray class]] ? d[@"Processes"] : nil;
	if ([procs containsObject:@(me)]) {
		*why = "listed in net.summyt.anathema.metal.plist";
		return YES;
	}
	*why = "not opted in";
	return NO;
}

@implementation AnathemaMetalDevice

// Metal makes the device with [[cls alloc] initWithAcceleratorPort:]. The decision is taken here, in +alloc: a
// process that did not opt in gets nil (Metal then has no device, as without the plugin), one that did gets an
// instance of the implementation's class, whose initializer Metal then calls. (Returning another object from -init
// would deallocate this one, and _MTLDevice's -dealloc expects its -init to have run.)
+ (id)allocWithZone:(NSZone *)zone
{
	// every instantiation is logged with its callers: CoreDisplay may ask for a device of its own
	{
		void *bt[10];
		int n = backtrace(bt, 10);
		char callers[400] = "";
		for (int i = 1; i < n && strlen(callers) < 300; i++) {
			Dl_info di;
			if (!dladdr(bt[i], &di) || !di.dli_fname) continue;
			const char *img = strrchr(di.dli_fname, '/');
			snprintf(callers + strlen(callers), sizeof callers - strlen(callers), "%s!%s < ", img ? img + 1 : di.dli_fname,
			         di.dli_sname ? di.dli_sname : "?");
		}
		os_log(gateLog(), "allocWithZone in %{public}s from %{public}s", getprogname(), callers);
	}
	const char *why = "";
	if (!optedIn(&why)) {
		os_log(gateLog(), "no Metal device for %{public}s: %{public}s", getprogname(), why);
		return nil;
	}
	NSBundle *me = [NSBundle bundleForClass:[AnathemaMetalDevice class]];
	NSString *lib = [me.bundlePath stringByAppendingPathComponent:@"Contents/Frameworks/libanametal.dylib"];
	if (!dlopen(lib.fileSystemRepresentation, RTLD_NOW | RTLD_LOCAL)) {
		os_log_error(gateLog(), "libanametal: %{public}s", dlerror());
		return nil;
	}
	Class impl = NSClassFromString(@"AnaDevice");
	if (!impl)
		return nil;
	os_log(gateLog(), "Metal device for %{public}s (%{public}s)", getprogname(), why);
	return [impl allocWithZone:zone];
}
@end
