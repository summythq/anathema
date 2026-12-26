// SPDX-License-Identifier: MIT
// device.mm: the layer's MTLDevice, a subclass of Metal's _MTLDevice (PROBE.md §8). Libraries, functions and MSL
// compiles stay with _MTLDevice and Apple's compiler service; this class answers identity, limits and features
// (spec 04 §4.2) and makes buffers, queues, pipelines and synchronization objects.
#import "runtime.h"
#import "texture.h"
#include "calltimes.h"
#import <IOKit/IOKitLib.h>
#import <objc/runtime.h>
#import <objc/message.h>
#include <execinfo.h>
#include <dlfcn.h>
#include <mach/mach_time.h>
#include <sys/sysctl.h>
#include <algorithm>
#include <string>
#include <mutex>
#include <set>

@interface MTLTargetDeviceArchitecture : NSObject
@end

id<MTLHeap> anaNewHeap(AnaDevice *d, MTLHeapDescriptor *desc);
static void anaTraceInherited(Class cls);
static void anaPatchGOTs(void);
static BOOL gTraceIdentity;

@implementation AnaDevice {
	AnaVk *_vk;
	io_connect_t _port;
	id _accelService;
	uint64_t _registryID;
	NSString *_name;
}

// Metal asserts conformsToProtocol:MTLDevice (and IOGPU's base MTLDeviceSPI) on registration; Apple's device
// classes declare both, _MTLDevice itself does not (PROBE.md §5)
+ (void)load
{
	NSDictionary *pl = [NSDictionary dictionaryWithContentsOfFile:@"/Library/Preferences/net.summyt.anathema.metal.plist"];
	const char *e = getenv("ANATHEMA_METAL_TRACE");
	if ((e && !strcmp(e, "1")) || [pl[@"TraceInherited"] boolValue]) {
		gTraceIdentity = YES;
		anaTraceInherited(self);
		anaPatchGOTs();
	}
	for (const char *n : {"MTLDevice", "MTLDeviceSPI"})
		if (Protocol *p = objc_getProtocol(n))
			class_addProtocol(self, p);
}

// selectors of MTLDeviceSPI and friends the layer does not implement (WindowServer asks for many): zero/nil, logged
- (NSMethodSignature *)methodSignatureForSelector:(SEL)s
{
	NSMethodSignature *sig = [super methodSignatureForSelector:s];
	return sig ? sig : anaForwardSignature(s);
}
- (void)forwardInvocation:(NSInvocation *)inv
{
	// traced inherited method (anaTraceInherited): log it once, then run _MTLDevice's own implementation
	SEL alias = sel_registerName((std::string("anaTraced_") + sel_getName(inv.selector)).c_str());
	if (class_getInstanceMethod(object_getClass(self), alias)) {
		static std::mutex lock;
		static std::set<std::string> seen;
		{
			std::lock_guard<std::mutex> g(lock);
			if (seen.insert(sel_getName(inv.selector)).second)
				anaLog("inherited call: -[_MTLDevice %s] in %s", sel_getName(inv.selector), getprogname());
		}
		inv.selector = alias;
		[inv invokeWithTarget:self];
		return;
	}
	anaForwardZero(self, inv);
}

// ---- tracing Metal's device lookups (with TraceInherited): the GOT entries of the loaded frameworks that point at
// MTLCopyDeviceForRegistryID / MTLCreateSystemDefaultDevice / MTLCopyAllDevices are redirected to wrappers that log
// the call and its result. Our dylib loads during the first lookup, so that one is not seen.
#include <mach-o/dyld.h>
#include <execinfo.h>
#include <mach-o/getsect.h>
#include <dlfcn.h>
#include <mach/mach.h>
static id (*gOrigCopyForReg)(uint64_t);
static id (*gOrigDefault)(void);
static NSArray *(*gOrigCopyAll)(void);
static id anaCopyForReg(uint64_t r)
{
	id d = gOrigCopyForReg(r);
	anaLog("MTLCopyDeviceForRegistryID(0x%llx) -> %s %p (registry 0x%llx) in %s, from %p", r, d ? object_getClassName(d) : "nil", d,
	       d ? [(id<MTLDevice>)d registryID] : 0ULL, getprogname(), __builtin_return_address(0));
	return d;
}
static id anaDefault(void)
{
	id d = gOrigDefault();
	anaLog("MTLCreateSystemDefaultDevice() -> %s %p in %s", d ? object_getClassName(d) : "nil", d, getprogname());
	return d;
}
static NSArray *anaCopyAll(void)
{
	NSArray *a = gOrigCopyAll();
	anaLog("MTLCopyAllDevices() -> %lu devices in %s", (unsigned long)a.count, getprogname());
	return a;
}
static void anaPatchGOTs(void)
{
	void *metal = dlopen("/System/Library/Frameworks/Metal.framework/Metal", RTLD_NOLOAD | RTLD_LAZY);
	if (!metal)
		return;
	struct { const char *name; void **orig; void *wrap; } fns[] = {
		{"MTLCopyDeviceForRegistryID", (void **)&gOrigCopyForReg, (void *)anaCopyForReg},
		{"MTLCreateSystemDefaultDevice", (void **)&gOrigDefault, (void *)anaDefault},
		{"MTLCopyAllDevices", (void **)&gOrigCopyAll, (void *)anaCopyAll}};
	for (auto &f : fns)
		*f.orig = dlsym(metal, f.name);
	unsigned patched = 0;
	for (uint32_t i = 0; i < _dyld_image_count(); i++) {
		const char *path = _dyld_get_image_name(i);
		if (!path || (!strstr(path, "CoreDisplay") && !strstr(path, "SkyLight") && !strstr(path, "QuartzCore")))
			continue;
		const struct mach_header_64 *h = (const struct mach_header_64 *)_dyld_get_image_header(i);
		for (const char *seg : {"__DATA_CONST", "__DATA", "__AUTH_CONST"})
			for (const char *sect : {"__got", "__la_symbol_ptr", "__auth_got"}) {
				unsigned long size = 0;
				void **p = (void **)getsectiondata(h, seg, sect, &size);
				if (!p)
					continue;
				for (unsigned long k = 0; k < size / sizeof(void *); k++)
					for (auto &f : fns)
						if (*f.orig && p[k] == *f.orig) {
							vm_address_t page = (vm_address_t)&p[k] & ~(vm_address_t)(vm_page_size - 1);
							vm_protect(mach_task_self(), page, vm_page_size, false, VM_PROT_READ | VM_PROT_WRITE | VM_PROT_COPY);
							p[k] = f.wrap;
							patched++;
						}
			}
	}
	anaLog("Metal lookup tracing: %u GOT entries redirected in %s", patched, getprogname());
}

// Tracing (plist key TraceInherited = YES in /Library/Preferences/net.summyt.anathema.metal.plist, or
// ANATHEMA_METAL_TRACE=1): every method AnaDevice inherits from _MTLDevice instead of implementing goes through
// forwardInvocation once, so the log names what a client (WindowServer, paired with its display) asks of the device
// beyond the layer. Struct returns over 16 bytes are left alone (NSInvocation and x86_64 disagree on some).
static void anaTraceInherited(Class cls)
{
	// only the MTLDevice/MTLDeviceSPI protocol methods AnaDevice inherits instead of implementing: hooking anything
	// else of _MTLDevice (allocation, NSObject plumbing, private helpers) broke instantiation in WindowServer
	std::set<std::string> done;
	unsigned hooked = 0;
	for (const char *pn : {"MTLDevice", "MTLDeviceSPI"}) {
		Protocol *p = objc_getProtocol(pn);
		if (!p)
			continue;
		for (int req = 1; req >= 0; req--) {
			unsigned n = 0;
			objc_method_description *ds = protocol_copyMethodDescriptionList(p, req, YES, &n);
			for (unsigned i = 0; i < n; i++) {
				SEL s = ds[i].name;
				std::string name = sel_getName(s);
				if (done.count(name) || name[0] == '_' || name[0] == '.')
					continue;
				done.insert(name);
				Method own = nullptr;
				unsigned mc = 0;
				Method *ms = class_copyMethodList(cls, &mc);
				for (unsigned k = 0; k < mc && !own; k++)
					if (method_getName(ms[k]) == s) own = ms[k];
				free(ms);
				Method inherited = class_getInstanceMethod(class_getSuperclass(cls), s);
				if (own || !inherited)
					continue;
				const char *types = method_getTypeEncoding(inherited);
				NSMethodSignature *sig = nil;
				@try { sig = [NSMethodSignature signatureWithObjCTypes:types]; } @catch (id e) {}
				if (!sig || (sig.methodReturnType[0] == '{' && sig.methodReturnLength > 16))
					continue;
				class_addMethod(cls, sel_registerName(("anaTraced_" + name).c_str()), method_getImplementation(inherited), types);
				class_addMethod(cls, s, (IMP)_objc_msgForward, types);
				hooked++;
			}
			free(ds);
		}
	}
	anaLog("tracing %u inherited MTLDevice/MTLDeviceSPI methods in %s", hooked, getprogname());
}

// who called (the first frames outside Metal.framework and this layer), for the identity log below
static std::string anaCallers()
{
	void *bt[12];
	int n = backtrace(bt, 12);
	std::string r;
	for (int i = 2; i < n && r.size() < 200; i++) {
		Dl_info di;
		if (!dladdr(bt[i], &di) || !di.dli_fname)
			continue;
		const char *img = strrchr(di.dli_fname, '/');
		img = img ? img + 1 : di.dli_fname;
		r += std::string(img) + "!" + (di.dli_sname ? di.dli_sname : "?") + " < ";
	}
	return r;
}
// identity calls Metal and CoreDisplay make on a device: logged once per (selector, instance, caller)
static void anaIdentityLog(id self, const char *what, uint64_t value)
{
	static std::mutex lock;
	static std::set<std::string> seen;
	std::string callers = anaCallers();
	char key[64];
	snprintf(key, sizeof key, "%p %s ", (__bridge void *)self, what);
	{
		std::lock_guard<std::mutex> g(lock);
		if (!seen.insert(key + callers).second)
			return;
	}
	anaLog("identity: -[AnaDevice %p %s] = %llu (0x%llx) in %s, from %s", (__bridge void *)self, what, value, value, getprogname(), callers.c_str());
}

// type and capability questions asked of the device (CoreDisplay may reject it on one of these): logged once per
// question and caller, when tracing (TraceInherited)
static void anaQuestion(id self, const char *what, const char *arg, BOOL answer)
{
	if (!gTraceIdentity)
		return;
	static std::mutex lock;
	static std::set<std::string> seen;
	std::string callers = anaCallers();
	std::string key = std::string(what) + " " + arg + " " + callers;
	{
		std::lock_guard<std::mutex> g(lock);
		if (!seen.insert(key).second)
			return;
	}
	anaLog("question: -[AnaDevice %s %s] = %s in %s, from %s", what, arg, answer ? "YES" : "NO", getprogname(), callers.c_str());
}
- (BOOL)respondsToSelector:(SEL)s
{
	BOOL r = [super respondsToSelector:s];
	anaQuestion(self, "respondsToSelector:", sel_getName(s), r);
	return r;
}
- (BOOL)conformsToProtocol:(Protocol *)p
{
	BOOL r = [super conformsToProtocol:p];
	anaQuestion(self, "conformsToProtocol:", p ? protocol_getName(p) : "nil", r);
	return r;
}
- (BOOL)isKindOfClass:(Class)c
{
	BOOL r = [super isKindOfClass:c];
	anaQuestion(self, "isKindOfClass:", c ? class_getName(c) : "nil", r);
	return r;
}
- (BOOL)isMemberOfClass:(Class)c
{
	BOOL r = [super isMemberOfClass:c];
	anaQuestion(self, "isMemberOfClass:", c ? class_getName(c) : "nil", r);
	return r;
}

- (instancetype)initWithAcceleratorPort:(io_connect_t)port
{
	anaIdentityLog(self, "initWithAcceleratorPort:", port);
	// _MTLDevice's -init runs first in every case: its -dealloc expects it
	if (!(self = [super init]))
		return nil;
	std::string why;
	AnaVk *vk = AnaVk::get(&why);
	if (!vk) {
		anaLog("no device: %s", why.c_str());
		return nil;
	}
	_vk = vk;
	_port = port;
	IORegistryEntryGetRegistryEntryID(port, &_registryID);
	// the driver's name, never the host GPU's (spec 04 §4.2: no vendor names that make clients refuse the device)
	_name = [NSString stringWithFormat:@"Anathema Metal (Vulkan: %s)", vk->driverName.c_str()];
	anaLog("device %s, registry id 0x%llx, Vulkan device %s", _name.UTF8String, _registryID, vk->props.deviceName);
	return self;
}

- (AnaVk *)vk { return _vk; }

// ---- what Metal's registration asks (PROBE.md §1, §3) ----
- (void)_setAcceleratorService:(id)service
{
	anaIdentityLog(self, "_setAcceleratorService:", (uint64_t)(uintptr_t)(__bridge void *)service);
	_accelService = service;
}
- (io_connect_t)acceleratorPort
{
	anaIdentityLog(self, "acceleratorPort", _port);
	return _port;
}
- (uint64_t)featureProfile { return 0; }
// Metal's registry-ID lookup (MTLCopyDeviceForRegistryID, which CoreDisplay uses to get the display's device) answers
// [[service weakDevice] _deviceWrapper]; _MTLDevice's own answer is nil, Apple's IOGPU devices answer self when no
// wrapper is set (gpu-cleanroom spec 01 §4-5)
- (id)_deviceWrapper { return self; }
// CoreDisplay's MetalDevice asks for this first (spec 03 step 1): compiles here are synchronous anyway
- (void)compilerPropagatesThreadPriority:(BOOL)yes {}
// metallib loads (CoreDisplay's default.metallib, spec 01 §2): _MTLDevice's own loader, logged with the result
- (id<MTLLibrary>)newLibraryWithFile:(NSString *)path error:(NSError **)error
{
	NSError *e = nil;
	id<MTLLibrary> l = [super newLibraryWithFile:path error:&e];
	anaLog("newLibraryWithFile %s in %s -> %s%s%s", path.UTF8String, getprogname(), l ? "ok" : "nil", e ? ": " : "",
	       e ? e.localizedDescription.UTF8String : "");
	if (error) *error = e;
	return l;
}
- (uint64_t)registryID
{
	anaIdentityLog(self, "registryID", _registryID);
	return _registryID;
}
- (NSString *)name { return _name; }
- (NSString *)vendorName { return @"Anathema"; }
- (NSString *)familyName { return @"Vulkan"; }
- (NSString *)productName { return @(_vk->driverName.c_str()); }

// ---- identity, limits, features (spec 04 §4.2) ----
- (MTLSize)maxThreadsPerThreadgroup
{
	const VkPhysicalDeviceLimits &l = _vk->props.limits;
	return MTLSizeMake(std::min(1024u, l.maxComputeWorkGroupSize[0]), std::min(1024u, l.maxComputeWorkGroupSize[1]),
	                   std::min(1024u, l.maxComputeWorkGroupSize[2]));
}
- (NSUInteger)maxThreadgroupMemoryLength { return std::min(32768u, _vk->props.limits.maxComputeSharedMemorySize) & ~15u; }
- (NSUInteger)maxBufferLength
{
	uint64_t m = _vk->maxBuffer ? _vk->maxBuffer : (1ull << 31);
	return (NSUInteger)std::min<uint64_t>(m, _vk->heapBytes ? _vk->heapBytes / 2 : m);
}
- (uint64_t)recommendedMaxWorkingSetSize
{
	if (_vk->props.deviceType == VK_PHYSICAL_DEVICE_TYPE_CPU) {
		uint64_t mem = 0;
		size_t len = sizeof mem;
		sysctlbyname("hw.memsize", &mem, &len, nullptr, 0);
		return mem / 4 * 3;
	}
	return _vk->heapBytes;
}
- (NSUInteger)currentAllocatedSize { return (NSUInteger)_vk->allocated.load(); }
// how the working set splits into the GPU's own memory and the computer's. With both zero Core Image rendered nothing
// at all and gave nil pictures
- (uint64_t)dedicatedMemorySize { return self.hasUnifiedMemory ? 0 : self.recommendedMaxWorkingSetSize; }
- (uint64_t)sharedMemorySize
{
	if (self.hasUnifiedMemory)
		return self.recommendedMaxWorkingSetSize;
	uint64_t mem = 0;
	size_t len = sizeof mem;
	sysctlbyname("hw.memsize", &mem, &len, nullptr, 0);
	return mem / 2;
}
- (BOOL)hasUnifiedMemory
{
	return _vk->props.deviceType == VK_PHYSICAL_DEVICE_TYPE_CPU || _vk->props.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU;
}
- (BOOL)isLowPower { return NO; }
- (BOOL)isHeadless { return NO; }
- (BOOL)isRemovable { return NO; }
// WindowServer and ControlCenter ask; no multiview/amplification in the translator, so only the trivial count
- (BOOL)supportsVertexAmplificationCount:(NSUInteger)count { return count == 1; }
- (MTLDeviceLocation)location { return MTLDeviceLocationBuiltIn; }
- (NSUInteger)locationNumber { return 0; }
- (uint64_t)maxTransferRate { return 0; }
- (uint64_t)peerGroupID { return 0; }
- (uint32_t)peerIndex { return 0; }
- (uint32_t)peerCount { return 0; }
- (BOOL)isDepth24Stencil8PixelFormatSupported { return NO; }
- (MTLArgumentBuffersTier)argumentBuffersSupport { return MTLArgumentBuffersTier1; } // tier 2 needs argument buffers (T3)
- (MTLReadWriteTextureTier)readWriteTextureSupport { return MTLReadWriteTextureTierNone; } // read_write textures: later
// what the device can really render with (spec 01 §1.2: a browser needs the honest answer)
- (BOOL)supportsTextureSampleCount:(NSUInteger)n
{
	if (n == 1) return YES;
	if (n > 64 || (n & (n - 1))) return NO;
	const VkPhysicalDeviceLimits &l = _vk->props.limits;
	return (l.framebufferColorSampleCounts & l.framebufferDepthSampleCounts & n) != 0;
}
- (BOOL)supportsRaytracing { return NO; }
- (BOOL)supportsFunctionPointers { return NO; }
- (BOOL)supportsDynamicLibraries { return NO; }
- (BOOL)supports32BitFloatFiltering { return NO; }
- (BOOL)supports32BitMSAA { return NO; }
- (BOOL)supportsBCTextureCompression { return NO; }
- (BOOL)areProgrammableSamplePositionsSupported { return NO; }
- (BOOL)areRasterOrderGroupsSupported { return NO; }
- (BOOL)supportsShaderBarycentricCoordinates { return NO; }
- (NSUInteger)maxArgumentBufferSamplerCount { return 0; }
- (BOOL)shouldMaximizeConcurrentCompilation { return NO; }
- (void)setShouldMaximizeConcurrentCompilation:(BOOL)v {}
- (NSUInteger)maximumConcurrentCompilationTaskCount { return 1; }

// GPU families (spec 04 §4.2.1, owner's decision: Mac2 + Metal3). Metal3 is only promised once T2 is complete
// (R4.2.2); ANATHEMA_METAL_CLAIM_METAL3=1 claims it now, for clients that refuse a device without it. Every
// question is logged with its caller once, to learn what 27 clients ask (R4.2.3).
- (BOOL)supportsFamily:(MTLGPUFamily)family
{
	BOOL yes = NO;
	switch ((NSInteger)family) {
	case 2001: case 2002: /* Mac1 (implied by Mac2), Mac2 */
	case 3001: case 3002: case 3003: /* Common1..3 */
	case 5001: /* Metal3 (owner decision: the layer claims Mac2 + Metal3) */
		yes = YES;
		break;
	default:
		yes = NO;
	}
	static std::mutex lock;
	static std::set<NSInteger> seen;
	{
		std::lock_guard<std::mutex> g(lock);
		if (seen.insert((NSInteger)family).second)
			anaLog("supportsFamily:%ld -> %s", (long)family, yes ? "YES" : "NO");
	}
	return yes;
}
// the macOS feature sets a Mac2-family GPU has (macOS_GPUFamily1_v1..v4, macOS_GPUFamily2_v1); older code asks these
// SPI WindowServer/CoreDisplay read: priority bands, and the texture size limits (Mac2-class values, 16K 2D)
- (BOOL)supportPriorityBand { return YES; }
- (NSUInteger)maxTextureWidth1D { return 16384; }
- (NSUInteger)maxTextureWidth2D { return 16384; }
- (NSUInteger)maxTextureHeight2D { return 16384; }
- (NSUInteger)maxTextureWidth3D { return 2048; }
- (NSUInteger)maxTextureHeight3D { return 2048; }
- (NSUInteger)maxTextureDepth3D { return 2048; }
- (NSUInteger)maxTextureDimensionCube { return 16384; }
- (NSUInteger)maxTextureLayers { return 2048; }
- (NSUInteger)maxTextureBufferWidth { return 1u << 28; }
// the rest of the limits Apple's devices state (_MTLDevice answers 0 to all of them when a subclass gives none). Core Image divides
// by the surface alignment (SIGFPE); the others are Metal's own numbers for Mac2, which this layer's bindings hold
// copied row by row, any pitch works. Core Image makes no texture on a surface whose pitch is not a multiple of these,
// and without an accelerator IOSurface pads rows to 32 only: with 64 here every narrow result (a 1x1 average) was nil
- (NSUInteger)iosurfaceTextureAlignmentBytes { return 16; }
- (NSUInteger)iosurfaceReadOnlyTextureAlignmentBytes { return 16; }
- (NSUInteger)deviceLinearTextureAlignmentBytes { return 256; }
- (NSUInteger)deviceLinearReadOnlyTextureAlignmentBytes { return 256; }
- (NSUInteger)linearTextureAlignmentBytes { return 256; }
- (NSUInteger)linearTextureArrayAlignmentBytes { return 256; }
- (NSUInteger)minConstantBufferAlignmentBytes { return 32; }
- (NSUInteger)minBufferNoCopyAlignmentBytes { return 4096; }
- (NSUInteger)maxColorAttachments { return 8; }
- (NSUInteger)maxViewportCount { return 16; }
- (NSUInteger)maxVertexAttributes { return 31; }
- (NSUInteger)maxVertexBuffers { return 31; }
- (NSUInteger)maxVertexTextures { return 128; }
- (NSUInteger)maxVertexSamplers { return 16; }
- (NSUInteger)maxVertexInlineDataSize { return 4096; }
- (NSUInteger)maxFragmentBuffers { return 31; }
- (NSUInteger)maxFragmentTextures { return 128; }
- (NSUInteger)maxFragmentSamplers { return 16; }
- (NSUInteger)maxFragmentInlineDataSize { return 4096; }
- (NSUInteger)maxComputeBuffers { return 31; }
- (NSUInteger)maxComputeTextures { return 128; }
- (NSUInteger)maxComputeSamplers { return 16; }
- (NSUInteger)maxComputeInlineDataSize { return 4096; }
- (NSUInteger)maxComputeLocalMemorySizes { return 31; }
- (NSUInteger)maxComputeThreadgroupMemory { return self.maxThreadgroupMemoryLength; }
- (NSUInteger)maxComputeThreadgroupMemoryAlignmentBytes { return 16; }
- (NSUInteger)maxTotalComputeThreadsPerThreadgroup { return std::min(1024u, _vk->props.limits.maxComputeWorkGroupInvocations); }
- (NSUInteger)maxFunctionConstantIndices { return 65536; }
- (NSUInteger)maxInterpolants { return 32; }
- (NSUInteger)maxInterpolatedComponents { return 124; }
- (NSUInteger)maxVisibilityQueryOffset { return 262136; }
- (BOOL)supportsFeatureSet:(MTLFeatureSet)fs { return (NSInteger)fs >= 10000 && (NSInteger)fs <= 10005; }

- (MTLSizeAndAlign)heapBufferSizeAndAlignWithLength:(NSUInteger)length options:(MTLResourceOptions)options
{
	return (MTLSizeAndAlign){(length + 255) & ~(NSUInteger)255, 256}; // R4.3.9
}
- (MTLSizeAndAlign)heapTextureSizeAndAlignWithDescriptor:(MTLTextureDescriptor *)desc
{
	// an estimate for heap budgeting: all levels, layers and samples of the texture, tightly packed
	const AnaFormat *f = anaFormat(desc.pixelFormat);
	uint64_t bytes = 0, w = desc.width, h = desc.height, dpt = desc.depth;
	for (NSUInteger l = 0; f && l < desc.mipmapLevelCount; l++) {
		uint64_t bw = (std::max<uint64_t>(1, w >> l) + f->blockW - 1) / f->blockW, bh = (std::max<uint64_t>(1, h >> l) + f->blockH - 1) / f->blockH;
		bytes += bw * bh * std::max<uint64_t>(1, dpt >> l) * f->bytes;
	}
	bool cube = desc.textureType == MTLTextureTypeCube || desc.textureType == MTLTextureTypeCubeArray;
	bytes *= desc.arrayLength * (cube ? 6 : 1) * std::max<NSUInteger>(1, desc.sampleCount);
	return (MTLSizeAndAlign){(NSUInteger)((bytes + 65535) & ~65535ull), 65536};
}
- (NSUInteger)minimumLinearTextureAlignmentForPixelFormat:(MTLPixelFormat)f { return 256; }
- (NSUInteger)minimumTextureBufferAlignmentForPixelFormat:(MTLPixelFormat)f { return 256; }

- (void)sampleTimestamps:(MTLTimestamp *)cpu gpuTimestamp:(MTLTimestamp *)gpu
{
	// GPU times are host times at observed points (R4.6.32: no timestamp queries on lavapipe)
	uint64_t t = mach_absolute_time();
	if (cpu) *cpu = t;
	if (gpu) *gpu = t;
}

- (id)targetDeviceArchitecture
{
	// binary-archive code checks the class (spec 05 §5.3); AIR is the only "binary" this device takes
	Class c = objc_getClass("MTLTargetDeviceArchitecture");
	return c ? [[c alloc] init] : nil;
}

// ---- objects ----
- (id<MTLCommandQueue>)newCommandQueue { return [[AnaCommandQueue alloc] initWithDevice:self maxCommandBufferCount:64]; }
- (id<MTLCommandQueue>)newCommandQueueWithMaxCommandBufferCount:(NSUInteger)n
{
	return [[AnaCommandQueue alloc] initWithDevice:self maxCommandBufferCount:n ? n : 64];
}
- (id<MTLCommandQueue>)newCommandQueueWithDescriptor:(MTLCommandQueueDescriptor *)d
{
	return [[AnaCommandQueue alloc] initWithDevice:self maxCommandBufferCount:d.maxCommandBufferCount ? d.maxCommandBufferCount : 64];
}

- (id<MTLBuffer>)newBufferWithLength:(NSUInteger)length options:(MTLResourceOptions)options
{
	return [[AnaBuffer alloc] initWithDevice:self length:length options:options bytes:nullptr noCopy:nullptr deallocator:nil];
}
- (id<MTLBuffer>)newBufferWithBytes:(const void *)p length:(NSUInteger)length options:(MTLResourceOptions)options
{
	return [[AnaBuffer alloc] initWithDevice:self length:length options:options bytes:p noCopy:nullptr deallocator:nil];
}
- (id<MTLBuffer>)newBufferWithBytesNoCopy:(void *)p length:(NSUInteger)length options:(MTLResourceOptions)options
                              deallocator:(void (^)(void *, NSUInteger))dealloc
{
	return [[AnaBuffer alloc] initWithDevice:self length:length options:options bytes:nullptr noCopy:p deallocator:dealloc];
}

- (id<MTLFence>)newFence { return [[AnaFence alloc] initWithDevice:self]; }
- (id<MTLEvent>)newEvent { return [[AnaSharedEvent alloc] initWithDevice:self]; }
- (id<MTLSharedEvent>)newSharedEvent { return [[AnaSharedEvent alloc] initWithDevice:self]; }
- (id<MTLSharedEvent>)newSharedEventWithHandle:(MTLSharedEventHandle *)h
{
	if (![h isKindOfClass:[AnaSharedEventHandle class]]) { // another device's handle means nothing here (R4.1.6)
		anaLog("newSharedEventWithHandle: not a handle of this layer (%s)", object_getClassName(h));
		return nil;
	}
	AnaSharedEvent *e = [[AnaSharedEvent alloc] initWithDevice:self handle:(AnaSharedEventHandle *)h];
	if (e) e.label = h.label;
	return e;
}

// ---- compute pipelines: every form ends in one place ----
- (id<MTLComputePipelineState>)anaPipeline:(MTLComputePipelineDescriptor *)desc options:(MTLPipelineOption)options
                                reflection:(MTLAutoreleasedComputePipelineReflection *)reflection error:(NSError **)error
{
	if (reflection)
		*reflection = nil;
	id<MTLFunction> fn = desc.computeFunction;
	if (!fn) {
		if (error) *error = anaError(MTLLibraryErrorDomain, MTLLibraryErrorUnsupported, @"no compute function");
		return nil;
	}
	AnaComputePipeline *p = [[AnaComputePipeline alloc] initWithDevice:self function:fn descriptor:desc error:error];
	// any reflection flag (unknown bits too) gives reflection built from the AIR metadata (R4.9.3)
	if (p && reflection && (options & ~(MTLPipelineOption)MTLPipelineOptionFailOnBinaryArchiveMiss))
		*reflection = anaComputeReflection(p.info);
	return p;
}
- (id<MTLComputePipelineState>)newComputePipelineStateWithFunction:(id<MTLFunction>)fn error:(NSError **)error
{
	MTLComputePipelineDescriptor *d = [MTLComputePipelineDescriptor new];
	d.computeFunction = fn;
	return [self anaPipeline:d options:MTLPipelineOptionNone reflection:nil error:error];
}
- (id<MTLComputePipelineState>)newComputePipelineStateWithFunction:(id<MTLFunction>)fn options:(MTLPipelineOption)o
                                                         reflection:(MTLAutoreleasedComputePipelineReflection *)r error:(NSError **)error
{
	MTLComputePipelineDescriptor *d = [MTLComputePipelineDescriptor new];
	d.computeFunction = fn;
	return [self anaPipeline:d options:o reflection:r error:error];
}
- (id<MTLComputePipelineState>)newComputePipelineStateWithDescriptor:(MTLComputePipelineDescriptor *)d options:(MTLPipelineOption)o
                                                           reflection:(MTLAutoreleasedComputePipelineReflection *)r error:(NSError **)error
{
	return [self anaPipeline:d options:o reflection:r error:error];
}
- (id<MTLComputePipelineState>)newComputePipelineStateWithDescriptor:(MTLComputePipelineDescriptor *)d error:(NSError **)error
{
	return [self anaPipeline:d options:MTLPipelineOptionNone reflection:nil error:error];
}
- (void)newComputePipelineStateWithFunction:(id<MTLFunction>)fn completionHandler:(MTLNewComputePipelineStateCompletionHandler)h
{
	dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
		NSError *e = nil;
		id p = [self newComputePipelineStateWithFunction:fn error:&e];
		h(p, e);
	});
}
- (void)newComputePipelineStateWithFunction:(id<MTLFunction>)fn options:(MTLPipelineOption)o
                          completionHandler:(MTLNewComputePipelineStateWithReflectionCompletionHandler)h
{
	dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
		NSError *e = nil;
		MTLComputePipelineReflection *r = nil;
		id p = [self newComputePipelineStateWithFunction:fn options:o reflection:&r error:&e];
		h(p, r, e);
	});
}
- (void)newComputePipelineStateWithDescriptor:(MTLComputePipelineDescriptor *)d options:(MTLPipelineOption)o
                            completionHandler:(MTLNewComputePipelineStateWithReflectionCompletionHandler)h
{
	dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
		NSError *e = nil;
		MTLComputePipelineReflection *r = nil;
		id p = [self anaPipeline:d options:o reflection:&r error:&e];
		h(p, r, e);
	});
}

// ---- not in T1: fail cleanly (nil, logged once by the caller-visible log) ----
- (id<MTLTexture>)newTextureWithDescriptor:(MTLTextureDescriptor *)d
{
	if (gLogCalls) anaLog("new texture: %s", d.description.UTF8String);
	if (d.storageMode == MTLStorageModeMemoryless)
		anaLog("memoryless texture: allocated as Private");
	if (d.textureType == MTLTextureTypeTextureBuffer) { // its own buffer
		const AnaFormat *f = anaFormat(d.pixelFormat);
		if (!f) return nil;
		AnaBuffer *b = [[AnaBuffer alloc] initWithDevice:self length:MAX(16, d.width * f->bytes) options:d.resourceOptions bytes:nullptr
		                                         noCopy:nullptr deallocator:nil];
		return b ? [[AnaBufferTexture alloc] initWithDevice:self buffer:b offset:0 bytesPerRow:d.width * f->bytes descriptor:d] : nil;
	}
	id<MTLTexture> t = [[AnaTexture alloc] initWithDevice:self descriptor:d surface:nullptr plane:0];
	if (gTraceRes) anaTraceRes("newTexture %s mips %lu", anaTexDesc(t), (unsigned long)d.mipmapLevelCount);
	return t;
}
- (id<MTLTexture>)newTextureWithDescriptor:(MTLTextureDescriptor *)d iosurface:(IOSurfaceRef)s plane:(NSUInteger)p
{
	if (gLogCalls) anaLog("new texture on surface %u plane %lu: %s", s ? IOSurfaceGetID(s) : 0, (unsigned long)p, d.description.UTF8String);
	if (!s)
		return nil;
	// the surface's size and element size must match (R4.11.5)
	const AnaFormat *f = anaFormat(d.pixelFormat);
	if (!f || IOSurfaceGetWidthOfPlane(s, p) < d.width || IOSurfaceGetHeightOfPlane(s, p) < d.height ||
	    (IOSurfaceGetBytesPerElementOfPlane(s, p) && IOSurfaceGetBytesPerElementOfPlane(s, p) != f->bytes)) {
		anaLog("newTextureWithDescriptor:iosurface: %lux%lu format %lu does not fit the surface (%zux%zu, %zu bytes per element)",
		       (unsigned long)d.width, (unsigned long)d.height, (unsigned long)d.pixelFormat, IOSurfaceGetWidthOfPlane(s, p),
		       IOSurfaceGetHeightOfPlane(s, p), IOSurfaceGetBytesPerElementOfPlane(s, p));
		return nil;
	}
	if (gLogCalls) anaLog("surface pitch %zu, %zux%zu", IOSurfaceGetBytesPerRowOfPlane(s, p), IOSurfaceGetWidthOfPlane(s, p), IOSurfaceGetHeightOfPlane(s, p));
	static std::atomic<int> made{0};
	int n = ++made;
	if (n <= 8 || (n & (n - 1)) == 0) // the first few and then every power of two: a pool that keeps making them is visible
		anaLog("IOSurface texture #%d: %lux%lu format %lu, surface id %u", n, (unsigned long)d.width, (unsigned long)d.height,
		       (unsigned long)d.pixelFormat, IOSurfaceGetID(s));
	return [[AnaTexture alloc] initWithDevice:self descriptor:d surface:s plane:p];
}
- (id<MTLSamplerState>)newSamplerStateWithDescriptor:(MTLSamplerDescriptor *)d { return [[AnaSamplerState alloc] initWithDevice:self descriptor:d]; }
- (id<MTLHeap>)newHeapWithDescriptor:(MTLHeapDescriptor *)d { return anaNewHeap(self, d); }
- (id<MTLDepthStencilState>)newDepthStencilStateWithDescriptor:(MTLDepthStencilDescriptor *)d
{
	return [[AnaDepthStencilState alloc] initWithDevice:self descriptor:d];
}
- (id<MTLRenderPipelineState>)newRenderPipelineStateWithDescriptor:(MTLRenderPipelineDescriptor *)d error:(NSError **)error
{
	return [[AnaRenderPipeline alloc] initWithDevice:self descriptor:d error:error];
}
- (id<MTLRenderPipelineState>)newRenderPipelineStateWithDescriptor:(MTLRenderPipelineDescriptor *)d options:(MTLPipelineOption)o
                                                        reflection:(MTLAutoreleasedRenderPipelineReflection *)r error:(NSError **)error
{
	if (r) *r = nil;
	AnaRenderPipeline *p = [[AnaRenderPipeline alloc] initWithDevice:self descriptor:d error:error];
	if (p && r && (o & ~(MTLPipelineOption)MTLPipelineOptionFailOnBinaryArchiveMiss)) { // reflection from the AIR metadata
		air2spv::KernelInfo vs = p.vsInfo, fs = p.fsInfo;
		*r = anaRenderReflection(vs, p.hasFragment ? &fs : nullptr);
	}
	return p;
}
- (void)newRenderPipelineStateWithDescriptor:(MTLRenderPipelineDescriptor *)d completionHandler:(MTLNewRenderPipelineStateCompletionHandler)h
{
	dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
		NSError *e = nil;
		id p = [self newRenderPipelineStateWithDescriptor:d error:&e];
		h(p, e);
	});
}
- (void)newRenderPipelineStateWithDescriptor:(MTLRenderPipelineDescriptor *)d options:(MTLPipelineOption)o
                           completionHandler:(MTLNewRenderPipelineStateWithReflectionCompletionHandler)h
{
	dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
		NSError *e = nil;
		MTLAutoreleasedRenderPipelineReflection r = nil;
		id p = [self newRenderPipelineStateWithDescriptor:d options:o reflection:&r error:&e];
		h(p, r, e);
	});
}
@end

// ---- heaps (R4.3.x): accounting only. Each resource is its own allocation (no sub-allocation, no aliasing: a
// placement heap's offsets are recorded but resources never share memory) ----
@interface AnaHeap : AnaObject <MTLHeap>
@end
@implementation AnaHeap {
	MTLHeapDescriptor *_desc;
	std::atomic<uint64_t> _used;
}
- (instancetype)initWithDevice:(AnaDevice *)d descriptor:(MTLHeapDescriptor *)desc
{
	if (!(self = [super initWithDevice:d]))
		return nil;
	_desc = [desc copy];
	_used = 0;
	return self;
}
- (id<MTLDevice>)device { return self.anaDevice; }
- (MTLStorageMode)storageMode { return _desc.storageMode; }
- (MTLCPUCacheMode)cpuCacheMode { return _desc.cpuCacheMode; }
- (MTLHazardTrackingMode)hazardTrackingMode { return _desc.hazardTrackingMode; }
- (MTLResourceOptions)resourceOptions
{
	return ((NSUInteger)_desc.storageMode << MTLResourceStorageModeShift) | ((NSUInteger)_desc.cpuCacheMode << MTLResourceCPUCacheModeShift) |
	       ((NSUInteger)_desc.hazardTrackingMode << MTLResourceHazardTrackingModeShift);
}
- (NSUInteger)size { return _desc.size; }
- (NSUInteger)usedSize { return (NSUInteger)_used.load(); }
- (NSUInteger)currentAllocatedSize { return _desc.size; }
- (MTLHeapType)type { return _desc.type; }
- (NSUInteger)maxAvailableSizeWithAlignment:(NSUInteger)alignment
{
	uint64_t u = _used.load();
	return u >= _desc.size ? 0 : (NSUInteger)((_desc.size - u) & ~(uint64_t)(std::max<NSUInteger>(alignment, 1) - 1));
}
- (MTLResourceOptions)optionsFor:(MTLResourceOptions)o
{
	// resources take the heap's storage mode (Metal requires them to match)
	return (o & ~(MTLResourceOptions)MTLResourceStorageModeMask) | ((NSUInteger)_desc.storageMode << MTLResourceStorageModeShift);
}
- (BOOL)take:(uint64_t)n
{
	uint64_t u = _used.load();
	do {
		if (u + n > _desc.size)
			return NO;
	} while (!_used.compare_exchange_weak(u, u + n));
	return YES;
}
- (id<MTLBuffer>)newBufferWithLength:(NSUInteger)length options:(MTLResourceOptions)options
{
	MTLSizeAndAlign sa = [self.anaDevice heapBufferSizeAndAlignWithLength:length options:options];
	if (_desc.type != MTLHeapTypePlacement && ![self take:sa.size])
		return nil;
	return [self.anaDevice newBufferWithLength:length options:[self optionsFor:options]];
}
- (id<MTLBuffer>)newBufferWithLength:(NSUInteger)length options:(MTLResourceOptions)options offset:(NSUInteger)offset
{
	if (offset + length > _desc.size)
		return nil;
	return [self.anaDevice newBufferWithLength:length options:[self optionsFor:options]];
}
- (id<MTLTexture>)newTextureWithDescriptor:(MTLTextureDescriptor *)d
{
	MTLSizeAndAlign sa = [self.anaDevice heapTextureSizeAndAlignWithDescriptor:d];
	if (_desc.type != MTLHeapTypePlacement && ![self take:sa.size])
		return nil;
	MTLTextureDescriptor *x = [d copy];
	x.storageMode = _desc.storageMode;
	return [self.anaDevice newTextureWithDescriptor:x];
}
- (id<MTLTexture>)newTextureWithDescriptor:(MTLTextureDescriptor *)d offset:(NSUInteger)offset
{
	MTLTextureDescriptor *x = [d copy];
	x.storageMode = _desc.storageMode;
	return [self.anaDevice newTextureWithDescriptor:x];
}
- (MTLPurgeableState)setPurgeableState:(MTLPurgeableState)state { return MTLPurgeableStateNonVolatile; }
@end

id<MTLHeap> anaNewHeap(AnaDevice *d, MTLHeapDescriptor *desc)
{
	if (!desc.size)
		return nil;
	return [[AnaHeap alloc] initWithDevice:d descriptor:desc];
}
