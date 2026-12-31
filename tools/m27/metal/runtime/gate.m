// SPDX-License-Identifier: MIT
// gate.m: AnathemaMetal.bundle's only code. Metal loads this bundle into every process that asks for a device once
// the kernel names it on our accelerator: by default where the GPU has a working 3D side, or with boot-arg anametal=1
// or 2 (AnathemaAccel/metal_policy.h; anametal=0: never). Who gets the device:
//   no anametal (the default, owner decision 2026-12-21): every process, as with anametal=2, but only when the Vulkan
//     device the layer would draw on is hardware (Venus on a host GPU, NVK, ANV, hasvk; vulkanHardware below). On a CPU
//     device (the host's lavapipe through Venus) every process is turned away, WindowServer too, which then
//     composites in software as before.
//   anametal=1 (normal builds, the "UI gate"): only processes that opt in: ANATHEMA_METAL=1 in their environment, or
//     their name in /Library/Preferences/net.summyt.anathema.metal.plist (array "Processes"); the desktop's own
//     processes (kNever) never get it, whatever they say.
//   anametal=2 (the lite profile only, owner decision 2026-12-16): every process, WindowServer and UI apps included,
//     except those named in the same plist's array "Never" or started with ANATHEMA_METAL=0 (to bisect crashes
//     without a new stick).
//   WindowServer, in every mode: only when the GPU display path is on (gpuDisplayPath below), since 2026-12-16 (owner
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
#include <vulkan/vulkan.h>
#include "vkneed.h"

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

// the value of the boot-arg anametal: -1 when absent (the default mode)
static int bootMode(void)
{
	static int mode = -2;
	if (mode >= -1)
		return mode;
	char args[1024] = {0};
	size_t n = sizeof args - 1;
	mode = -1;
	if (sysctlbyname("kern.bootargs", args, &n, NULL, 0) == 0)
		for (char *t = strtok(args, " "); t; t = strtok(NULL, " "))
			if (!strncmp(t, "anametal=", 9))
				mode = atoi(t + 9);
	return mode;
}

// Is the GPU display path really on? WindowServer composites the display with Metal only when both hold:
//   - display pipes: AnathemaGA leaves IOAccelDisplayPipeCapabilities in the registry only where it makes pipes
//     (virtio-gpu with Metal on, anaiop not 0), so this is what the kernel decided, not what a boot-arg asked for;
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

// The Vulkan device the layer would draw on, picked as runtime/vk.mm picks it (ANATHEMA_METAL_VK or the plist's
// VulkanDevice by name, else a Vulkan 1.3 GPU before a CPU device; guest-side lavapipe is not in the loader's path, so
// only what Venus forwards counts). Once per process, and only where the default mode would hand out the device.
// Returns YES for a hardware device; why says what was found.
static BOOL vulkanHardware(const char **why)
{
	static BOOL hw;
	static char reason[200];
	static dispatch_once_t once;
	dispatch_once(&once, ^{
		static const char *const loaders[] = {"/Library/Anathema/Vulkan/lib/libvulkan.1.dylib", "/usr/local/lib/libvulkan.1.dylib",
		                                      "libvulkan.1.dylib"};
		void *loader = NULL;
		for (int i = 0; i < 3 && !loader; i++)
			loader = dlopen(loaders[i], RTLD_NOW | RTLD_LOCAL);
		if (!loader) {
			snprintf(reason, sizeof reason, "no Vulkan loader");
			return;
		}
		PFN_vkGetInstanceProcAddr gipa = (PFN_vkGetInstanceProcAddr)dlsym(loader, "vkGetInstanceProcAddr");
		PFN_vkCreateInstance create = gipa ? (PFN_vkCreateInstance)gipa(NULL, "vkCreateInstance") : NULL;
		if (!create) {
			snprintf(reason, sizeof reason, "the Vulkan loader lacks vkCreateInstance");
			return;
		}
		VkApplicationInfo app = {VK_STRUCTURE_TYPE_APPLICATION_INFO};
		app.pApplicationName = "Anathema Metal gate";
		app.apiVersion = VK_API_VERSION_1_3;
		VkInstanceCreateInfo ici = {VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};
		ici.pApplicationInfo = &app;
		VkInstance inst = VK_NULL_HANDLE;
		VkResult r = create(&ici, NULL, &inst);
		if (r != VK_SUCCESS) {
			snprintf(reason, sizeof reason, "vkCreateInstance failed (%d)", r);
			return;
		}
		PFN_vkEnumeratePhysicalDevices enumerate = (PFN_vkEnumeratePhysicalDevices)gipa(inst, "vkEnumeratePhysicalDevices");
		PFN_vkGetPhysicalDeviceProperties props = (PFN_vkGetPhysicalDeviceProperties)gipa(inst, "vkGetPhysicalDeviceProperties");
		PFN_vkDestroyInstance destroy = (PFN_vkDestroyInstance)gipa(inst, "vkDestroyInstance");
		const char *want = getenv("ANATHEMA_METAL_VK");
		NSString *plistWant = nil;
		if (!want) {
			NSDictionary *d = [NSDictionary dictionaryWithContentsOfFile:@"/Library/Preferences/net.summyt.anathema.metal.plist"];
			plistWant = [d[@"VulkanDevice"] isKindOfClass:[NSString class]] ? d[@"VulkanDevice"] : nil;
			want = plistWant.UTF8String;
		}
		uint32_t np = 0;
		VkPhysicalDevice pds[16];
		if (enumerate && props) {
			enumerate(inst, &np, NULL);
			if (np > 16) np = 16;
			enumerate(inst, &np, pds);
		}
		int bestScore = -1;
		VkPhysicalDevice bestDevice = VK_NULL_HANDLE;
		VkPhysicalDeviceProperties best = {0};
		uint32_t newest = 0;
		for (uint32_t i = 0; i < np; i++) {
			VkPhysicalDeviceProperties p;
			props(pds[i], &p);
			if (p.apiVersion > newest) newest = p.apiVersion;
			if (p.apiVersion < VK_API_VERSION_1_3)
				continue;
			int score = p.deviceType == VK_PHYSICAL_DEVICE_TYPE_CPU ? 1 : 2;
			if (want && strstr(p.deviceName, want))
				score = 10;
			if (score > bestScore) {
				bestScore = score;
				best = p;
				bestDevice = pds[i];
			}
		}
		// Intel with AnathemaGen9 only: a device that vk.mm would refuse counts as none, so that the driver hears of it
		bool lacks = false;
		io_service_t gen9 = bestScore < 0 ? 0 : IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("AnathemaGen9"));
		if (gen9) {
			IOObjectRelease(gen9);
			PFN_vkGetPhysicalDeviceFeatures2 features = (PFN_vkGetPhysicalDeviceFeatures2)gipa(inst, "vkGetPhysicalDeviceFeatures2");
			VkPhysicalDeviceVulkan12Features f12 = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES};
			VkPhysicalDeviceFeatures2 f2 = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2, &f12};
			if (features) features(bestDevice, &f2);
			lacks = !anaVkEnough(&f12, &f2.features);
		}
		if (destroy) destroy(inst, NULL);
		if (lacks) {
			snprintf(reason, sizeof reason, "Vulkan device %s lacks a feature the layer needs", best.deviceName);
			return;
		}
		if (bestScore < 0) {
			// (a GPU with only Vulkan 1.2, such as Haswell's hasvk, is hardware but the layer needs 1.3)
			snprintf(reason, sizeof reason, "no Vulkan 1.3 device (%u devices, newest Vulkan %u.%u)", np, VK_API_VERSION_MAJOR(newest),
			         VK_API_VERSION_MINOR(newest));
			return;
		}
		hw = best.deviceType != VK_PHYSICAL_DEVICE_TYPE_CPU;
		snprintf(reason, sizeof reason, "%s Vulkan device %s", hw ? "hardware" : "CPU", best.deviceName);
	});
	*why = reason;
	return hw;
}

// On a CPU device (or none the layer can use: no Vulkan package, no Vulkan 1.3 device) the kernel's default (Metal and display pipes on wherever the GPU has a 3D side) is wrong, and only
// this side can tell: a WindowServer turned away while the pipes are there never draws. WindowServer (or root) asks
// AnathemaVirtGPU to turn both off for the rest of the boot (ANVGPU_METAL_CPU), and other processes no longer load
// this bundle at all. CoreDisplay opens the display pipes before it asks for a Metal device, so the WindowServer that
// finds the CPU device already holds pipes and would stay black: it exits once, right after the kernel turned them
// off (never when they already were, so it cannot loop), and launchd starts a WindowServer that finds no pipes and no
// plugin and composites in software exactly as with anametal=0.
static void turnOffOnGen9(const char *found);

static void turnOffOnCPU(const char *found)
{
	if (getuid() != 0 && getuid() != 88)
		return;
	io_service_t s = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("AnathemaVirtGPU"));
	if (!s) {
		turnOffOnGen9(found);
		return;
	}
	io_connect_t c = 0;
	uint64_t now = 0;
	kern_return_t kr = IOServiceOpen(s, mach_task_self(), 0, &c);
	IOObjectRelease(s);
	if (kr == KERN_SUCCESS) {
		uint32_t n = 1;
		kr = IOConnectCallScalarMethod(c, 22 /* ANVGPU_METAL_CPU */, NULL, 0, &now, &n);
		IOServiceClose(c);
	}
	os_log(gateLog(), "%{public}s: Metal and display pipes turned off for this boot (%{public}s: 0x%x, now %llu)", found,
	       getprogname(), kr, now);
	if (kr == KERN_SUCCESS && now == 1 && !strcmp(getprogname(), "WindowServer")) {
		os_log(gateLog(), "WindowServer restarts without display pipes (it opened them before the Metal device)");
		_exit(75); // EX_TEMPFAIL; launchd keeps WindowServer alive
	}
}

// The same on an Intel chip that AnathemaGen9 offers to the desktop: a client of this type tells the driver that there is no
// Vulkan device for it. It takes the chip away from the desktop and answers kIOReturnOffline to the one who told it first;
// any other answer (no such driver, not offered, told before) changes nothing here, so WindowServer can't restart in a loop.
#define kGen9NoVulkan 0x6e6f566bu // 'noVk'
static void turnOffOnGen9(const char *found)
{
	// only WindowServer speaks for the desktop: another program's report could reach the driver after WindowServer opened
	// its pipes and before it looks for a device, and then nobody would restart it
	if (strcmp(getprogname(), "WindowServer"))
		return;
	io_service_t s = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("AnathemaGen9"));
	if (!s)
		return;
	io_connect_t c = 0;
	kern_return_t kr = IOServiceOpen(s, mach_task_self(), kGen9NoVulkan, &c);
	IOObjectRelease(s);
	if (kr == KERN_SUCCESS)
		IOServiceClose(c);
	os_log(gateLog(), "%{public}s: AnathemaGen9 told that the desktop has no Vulkan device (%{public}s: 0x%x)", found, getprogname(), kr);
	if (kr == kIOReturnOffline && !strcmp(getprogname(), "WindowServer")) {
		os_log(gateLog(), "WindowServer restarts without display pipes (it opened them before the Metal device)");
		_exit(75); // EX_TEMPFAIL; launchd keeps WindowServer alive
	}
}

static BOOL optedIn(const char **why)
{
	const char *me = getprogname();
	BOOL ws = !strcmp(me, "WindowServer");
	if (ws && !gpuDisplayPath(why))
		return NO;
	const char *e = getenv("ANATHEMA_METAL");
	NSDictionary *d = [NSDictionary dictionaryWithContentsOfFile:@"/Library/Preferences/net.summyt.anathema.metal.plist"];
	const int mode = bootMode();
	if (mode == 2 || mode == -1) { // lite, and the default: no UI gate
		NSArray *never = [d[@"Never"] isKindOfClass:[NSArray class]] ? d[@"Never"] : nil;
		if ([never containsObject:@(me)]) {
			*why = mode == 2 ? "anametal=2, listed under Never in net.summyt.anathema.metal.plist"
			                 : "listed under Never in net.summyt.anathema.metal.plist";
			return NO;
		}
		if (e && !strcmp(e, "0")) {
			*why = mode == 2 ? "anametal=2, ANATHEMA_METAL=0" : "ANATHEMA_METAL=0";
			return NO;
		}
		if (mode == -1) {
			static char line[260];
			const char *vk = "";
			BOOL hw = vulkanHardware(&vk);
			snprintf(line, sizeof line, "default mode, %s%s", vk, hw ? "" : ": turned away (anametal=1 or 2 to use it anyway)");
			*why = line;
			if (!hw) turnOffOnCPU(vk);
			return hw;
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
