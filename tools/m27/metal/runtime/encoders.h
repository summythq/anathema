// SPDX-License-Identifier: MIT
// encoders.h: the command buffer as its encoders see it (queue.mm: compute and blit; render.mm: render)
#pragma once
#import "runtime.h"

@class AnaCommandBuffer;
@class AnaTexture;

bool anaDumpWanted(AnaTexture *t);

@interface AnaCommandQueue ()
- (void)committed:(AnaCommandBuffer *)cb;
- (uint64_t)enqueueSeq;
// schedQ: scheduled handlers; doneQ: waits for the GPU, in commit order; handlerQ: completed handlers, in commit order.
// schedQ and handlerQ run on the client's completion queue when it set one (setCompletionQueue:, SPI), doneQ never
// does, so a client's serial queue is not held while the GPU works
@property(nonatomic, readonly) dispatch_queue_t schedQ, doneQ, handlerQ;
- (void)releaseSlot;
@end

struct AnaSegment {
	VkCommandBuffer cb = VK_NULL_HANDLE;
	std::vector<std::pair<AnaSharedEvent *, uint64_t>> waitsBefore, signalsAfter;
	uint64_t value = 0;
};

@interface AnaCommandBuffer : AnaObject <MTLCommandBuffer>
- (instancetype)initWithQueue:(AnaCommandQueue *)q retained:(BOOL)retained errorOptions:(MTLCommandBufferErrorOption)eo;
- (VkCommandBuffer)vkcb;
- (uint64_t)upload:(const void *)data length:(size_t)n;
- (uint64_t)upload:(const void *)data length:(size_t)n buffer:(VkBuffer *)vb offset:(uint64_t *)off;
- (void *)uploadPointerFor:(uint64_t)addr; // the CPU address of upload memory (valid until the command buffer goes)
- (void)keepBuffer:(AnaBuffer *)b;
- (void)keepObject:(id)o;
- (void)encoderEnded;
- (void)fenceUpdated:(AnaFence *)f;
- (void)fenceWaited:(AnaFence *)f;
- (void)submitOnQueue; // runs on the queue's submission queue
// work done when the GPU work completed, before the completed handlers (IOSurface write-back, R4.11.3)
- (void)onComplete:(dispatch_block_t)block;
// a texture used by this command buffer: an IOSurface texture's CPU contents are uploaded first if they changed
- (void)useTexture:(AnaTexture *)t;
// a texture written by this command buffer: an IOSurface texture is read back at completion
- (void)wroteTexture:(AnaTexture *)t;
// debug (plist DumpTargets = array of "WxH" strings, or "all"): a copy of the texture as it is at this point of the
// command buffer, written to /var/tmp/anadump/<seq>-<w>x<h>-f<fmt>.ppm (+ .alpha.pgm) when the command buffer completes
- (void)dumpTexture:(AnaTexture *)t tag:(NSString *)tag;
// encoders that record outside a render pass (uploads before it) need to know whether one is open
@property(nonatomic) BOOL inRenderPass;
@property(nonatomic) uint64_t seq;
@property(nonatomic, readonly) uint64_t anaFenceTicket; // process-wide, identifies this command buffer for fences
@end

static inline void fullBarrier(AnaVk *vk, VkCommandBuffer cb, VkPipelineStageFlags dst = VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
                        VkAccessFlags dstAccess = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT)
{
	VkMemoryBarrier mb{VK_STRUCTURE_TYPE_MEMORY_BARRIER, nullptr, VK_ACCESS_MEMORY_WRITE_BIT, dstAccess};
	vk->vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, dst, 0, 1, &mb, 0, nullptr, 0, nullptr);
}


id<MTLRenderCommandEncoder> anaRenderEncoder(AnaCommandBuffer *cb, MTLRenderPassDescriptor *d); // render.mm
