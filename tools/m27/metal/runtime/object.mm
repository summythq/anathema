// SPDX-License-Identifier: MIT
// object.mm: the common base of the layer's Metal objects, and errors.
#import "runtime.h"
#import <IOSurface/IOSurface.h>
#include <cstdarg>
#include <mutex>
#import <objc/runtime.h>
#include <map>
#include <atomic>
#include <set>
#include <string>

NSError *anaError(NSString *domain, NSInteger code, NSString *fmt, ...)
{
	va_list ap;
	va_start(ap, fmt);
	NSString *msg = [[NSString alloc] initWithFormat:fmt arguments:ap];
	va_end(ap);
	anaLog("%s", msg.UTF8String);
	return [NSError errorWithDomain:domain code:code userInfo:@{NSLocalizedDescriptionKey : msg}];
}

// the type of a selector from the loaded MTL* protocols (the same lookup the probe used)
static const char *protoTypes(SEL s)
{
	static std::mutex lock;
	static std::map<SEL, std::string> cache;
	std::lock_guard<std::mutex> g(lock);
	auto it = cache.find(s);
	if (it != cache.end())
		return it->second.empty() ? nullptr : it->second.c_str();
	unsigned n = 0;
	Protocol *__unsafe_unretained *all = objc_copyProtocolList(&n);
	std::string types;
	for (unsigned i = 0; i < n && types.empty(); i++) {
		if (strncmp(protocol_getName(all[i]), "MTL", 3))
			continue;
		for (int req = 1; req >= 0 && types.empty(); req--) {
			objc_method_description d = protocol_getMethodDescription(all[i], s, req, YES);
			if (d.types)
				types = d.types;
		}
	}
	free(all);
	cache[s] = types;
	return types.empty() ? nullptr : cache[s].c_str();
}

// the safety net for selectors the layer does not implement (also used by AnaDevice, whose base is Metal's _MTLDevice):
// the signature from the MTL* protocols, and a zero/nil answer logged once per class and selector
NSMethodSignature *anaForwardSignature(SEL s)
{
	const char *t = protoTypes(s);
	return [NSMethodSignature signatureWithObjCTypes:t ? t : "@@:"];
}

void anaForwardZero(id self, NSInvocation *inv)
{
	static std::mutex lock;
	static std::set<std::string> seen;
	std::string key = std::string(class_getName(object_getClass(self))) + " " + sel_getName(inv.selector);
	{
		std::lock_guard<std::mutex> g(lock);
		if (seen.insert(key).second)
			anaLog("not implemented: -[%s] (answered with zero) in %s", key.c_str(), getprogname());
	}
	NSUInteger n = inv.methodSignature.methodReturnLength;
	if (n) {
		std::vector<uint8_t> z(n, 0);
		[inv setReturnValue:z.data()];
	}
}

// diagnostics: in a process that loaded the layer, name the receiver class and selector of every unrecognized
// selector before NSObject raises (crash reports redact the selector; WindowServer died in MPS this way)
static IMP gOrigDNRS;
static void anaDoesNotRecognize(id self, SEL _cmd, SEL s)
{
	anaLog("unrecognized selector: -[%s %s] in %s", class_getName(object_getClass(self)), sel_getName(s), getprogname());
	((void (*)(id, SEL, SEL))gOrigDNRS)(self, _cmd, s);
}
__attribute__((constructor)) static void anaHookUnrecognized(void)
{
	Method m = class_getInstanceMethod([NSObject class], @selector(doesNotRecognizeSelector:));
	if (m)
		gOrigDNRS = method_setImplementation(m, (IMP)anaDoesNotRecognize);
}

static uint64_t gTraceResMax = 400;
bool gTraceRes = [] {
	const char *e = getenv("ANATHEMA_METAL_TRACE_RES");
	NSDictionary *pl = [NSDictionary dictionaryWithContentsOfFile:@"/Library/Preferences/net.summyt.anathema.metal.plist"];
	// a number (env or plist) above 1 is the count logged in full
	long long n = e ? atoll(e) : [pl[@"TraceResources"] longLongValue];
	if (n > 1) gTraceResMax = (uint64_t)n;
	return n >= 1;
}();

void anaTraceRes(const char *fmt, ...)
{
	static std::atomic<uint64_t> n{0};
	uint64_t k = ++n;
	if (k > gTraceResMax && (k & (k - 1))) return;
	char buf[512];
	va_list ap;
	va_start(ap, fmt);
	vsnprintf(buf, sizeof buf, fmt, ap);
	va_end(ap);
	anaLog("res %llu: %s", (unsigned long long)k, buf);
}

const char *anaTexDesc(id obj)
{
	static NSMapTable *ids = [NSMapTable weakToStrongObjectsMapTable];
	static std::mutex m;
	static uint64_t next = 0;
	static thread_local char buf[4][256];
	static thread_local int which = 0;
	char *b = buf[which = (which + 1) & 3];
	if (!obj) { snprintf(b, 256, "nil"); return b; }
	id<MTLTexture> t = (id<MTLTexture>)obj;
	uint64_t num;
	{
		std::lock_guard<std::mutex> g(m);
		NSNumber *v = [ids objectForKey:obj];
		if (!v) { v = @(++next); [ids setObject:v forKey:obj]; }
		num = v.unsignedLongLongValue;
	}
	IOSurfaceRef s = t.iosurface;
	NSString *name = t.label;
	if (s && !name.length) { // the surface's own name ("Flattened copy (wid = ...)", a window's title...)
		CFTypeRef v = IOSurfaceCopyValue(s, kIOSurfaceName);
		if (v && CFGetTypeID(v) == CFStringGetTypeID()) name = [(__bridge NSString *)v copy];
		if (v) CFRelease(v);
	}
	snprintf(b, 256, "#%llu %lux%lu fmt %lu type %lu usage %lu storage %lu%s%s%s%.90s%s", (unsigned long long)num, (unsigned long)t.width,
	         (unsigned long)t.height, (unsigned long)t.pixelFormat, (unsigned long)t.textureType, (unsigned long)t.usage,
	         (unsigned long)t.storageMode, s ? " iosurface " : "", s ? [NSString stringWithFormat:@"%u", IOSurfaceGetID(s)].UTF8String : "",
	         name.length ? " '" : "", name.UTF8String ?: "", name.length ? "'" : "");
	return b;
}

@implementation AnaObject {
	__weak AnaDevice *_dev;
	int _responsibleProcess;
}

- (instancetype)initWithDevice:(AnaDevice *)device
{
	if ((self = [super init]))
		_dev = device;
	return self;
}

- (AnaDevice *)anaDevice { return _dev; }
// SPI WindowServer sets on resources it makes for clients (memory accounting) and reads back; no protected content here
- (void)setResponsibleProcess:(int)pid { _responsibleProcess = pid; }
- (int)responsibleProcess { return _responsibleProcess; }
- (uint64_t)protectionOptions { return 0; }
- (uint64_t)globalTraceObjectID // SPI: an id unique to the object (capture/trace tools and MPS ask for it)
{
	static std::atomic<uint64_t> next{1};
	@synchronized(self) {
		NSNumber *n = objc_getAssociatedObject(self, @selector(globalTraceObjectID));
		if (!n) {
			n = @(next++);
			objc_setAssociatedObject(self, @selector(globalTraceObjectID), n, OBJC_ASSOCIATION_RETAIN);
		}
		return n.unsignedLongLongValue;
	}
}
- (id<MTLDevice>)device { return _dev; }

- (NSMethodSignature *)methodSignatureForSelector:(SEL)s
{
	NSMethodSignature *sig = [super methodSignatureForSelector:s];
	return sig ? sig : anaForwardSignature(s);
}

- (void)forwardInvocation:(NSInvocation *)inv { anaForwardZero(self, inv); }
@end
