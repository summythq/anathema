// SPDX-License-Identifier: MIT
// runtime.h: Metal objects on Vulkan (spec 04), T1: device, buffers, command queues and buffers, compute and blit
// encoders, compute pipelines, fences and events. Objective-C++ with ARC.
#pragma once
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <memory>
#include <mutex>
#include <vector>
#include "../air2spv/abi.h"
#include "../air2spv/air2spv.h"
#include "vk.h"

// Metal.framework's private device base class (PROBE.md: Metal accepts only its subclasses)
@interface _MTLDevice : NSObject <MTLDevice>
@end

// a Vulkan buffer that lives until its last user (a buffer object or an in-flight command buffer) lets go
struct AnaMem {
	AnaAlloc a;
	bool recycled = false; // from AnaVk::takeRecycled: goes back there
	explicit AnaMem(const AnaAlloc &x) : a(x) {}
	~AnaMem() { recycled ? AnaVk::get()->giveRecycled(a) : AnaVk::get()->free(a); }
};
using AnaMemRef = std::shared_ptr<AnaMem>;

@class AnaDevice;

// base of every object: label, device, and a safety net for selectors the layer does not implement yet:
// they are logged once and answered with zero/nil instead of raising (spec 04 R4.14.6)
@interface AnaObject : NSObject
@property(nonatomic, copy) NSString *label;
@property(nonatomic, readonly, weak) AnaDevice *anaDevice;
- (instancetype)initWithDevice:(AnaDevice *)device;
@end

@interface AnaDevice : _MTLDevice <MTLDevice>
@property(nonatomic, readonly) AnaVk *vk;
- (instancetype)initWithAcceleratorPort:(io_connect_t)port;
@end

@interface AnaBuffer : AnaObject <MTLBuffer>
// a new Private buffer is zeroed by the first command buffer that uses it (in its prologue), not with a wait at
// creation; YES once, to the caller that must record the fill
- (BOOL)takeNeedsZero;
@property(nonatomic, readonly) AnaMemRef mem;
@property(nonatomic, readonly) NSUInteger length;
@property(nonatomic, readonly) MTLResourceOptions resourceOptions;
@property(nonatomic, readonly) void *clientBytes; // newBufferWithBytesNoCopy: the client's pages, when they are copied in and out
- (instancetype)initWithDevice:(AnaDevice *)d length:(NSUInteger)len options:(MTLResourceOptions)opt bytes:(const void *)bytes
                         noCopy:(void *)noCopy deallocator:(void (^)(void *, NSUInteger))dealloc;
@end

@interface AnaComputePipeline : AnaObject <MTLComputePipelineState>
- (instancetype)initWithDevice:(AnaDevice *)d function:(id<MTLFunction>)fn descriptor:(MTLComputePipelineDescriptor *)desc
                         error:(NSError **)error;
@property(nonatomic, readonly) air2spv::KernelInfo info;
@property(nonatomic, readonly) AnaMemRef constData;
// the Vulkan pipeline for a threadgroup size and threadgroup memory lengths (cached; created on first use)
- (VkPipeline)variantForSize:(MTLSize)tg tgmem:(const uint32_t *)lengths error:(NSString **)err;
@end

MTLComputePipelineReflection *anaComputeReflection(const air2spv::KernelInfo &info);
MTLRenderPipelineReflection *anaRenderReflection(const air2spv::KernelInfo &vs, const air2spv::KernelInfo *fs);
std::vector<uint8_t> anaFunctionAIR(id<MTLFunction> fn); // -[MTLFunction bitcodeData] (PROBE.md §2)
air2spv::Options anaTranslatorOptions(AnaVk *vk);
// a pipeline descriptor's linked functions (functions + privateFunctions) for the translator; WHAT names the stage in the log
std::vector<air2spv::Options::Linked> anaLinkedFunctions(MTLLinkedFunctions *lf, const char *what);
NSMethodSignature *anaForwardSignature(SEL s); // object.mm: the unimplemented-selector safety net
void anaForwardZero(id self, NSInvocation *inv);

@interface AnaCommandQueue : AnaObject <MTLCommandQueue>
- (instancetype)initWithDevice:(AnaDevice *)d maxCommandBufferCount:(NSUInteger)n;
@end

@interface AnaFence : AnaObject <MTLFence>
- (void)noteUpdate:(uint64_t)ticket;
- (uint64_t)lastUpdate;
- (BOOL)waitSubmitted:(uint64_t)ticket timeoutMS:(uint64_t)ms;
+ (void)submitted:(uint64_t)ticket;
@end

@class AnaSharedEventHandle;
@interface AnaSharedEvent : AnaObject <MTLSharedEvent>
- (void)raiseTo:(uint64_t)value; // a GPU or CPU signal: the value never decreases (R4.10.22)
- (BOOL)waitFor:(uint64_t)value timeoutMS:(uint64_t)ms;
// an event of another process, from its handle's shared-memory name (R4.10.25); nil if it cannot be opened
- (instancetype)initWithDevice:(AnaDevice *)d handle:(AnaSharedEventHandle *)h;
@end

// MTLSharedEventHandle of our events: carries the name of the shared memory that holds the value
@interface AnaSharedEventHandle : MTLSharedEventHandle
@property(nonatomic, copy) NSString *anaName, *anaLabel; // anaName: the shm page (fallback); else the kernel token
@property(nonatomic) uint64_t anaTokenLo, anaTokenHi;
@end

NSError *anaError(NSString *domain, NSInteger code, NSString *fmt, ...) NS_FORMAT_FUNCTION(3, 4);
// resource tracing (plist key TraceResources or ANATHEMA_METAL_TRACE_RES=1): texture creation, binds, dispatches,
// blits and CPU reads/writes, to see what a system client (WindowServer) does with the layer; the first 400 events
// (or the number given instead of 1), then every power of two
extern bool gTraceRes;
// plist Recycle (default on): memory of buffers over client memory and images of linear textures over them are kept and
// used again (AnaVk::takeRecycled, texture.mm); false: made and freed every time, for comparisons
extern bool gRecycle;
void anaTraceRes(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
const char *anaTexDesc(id t); // "#n 64x64 fmt 80 usage 3 shared iosurface 12" (a per-texture number)
