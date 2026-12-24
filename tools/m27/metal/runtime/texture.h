// SPDX-License-Identifier: MIT
// texture.h: textures (texture.mm), samplers, depth-stencil states and render pipelines (render.mm)
#pragma once
#import "runtime.h"
#import "formats.h"
#include <IOSurface/IOSurfaceRef.h>
#include <map>
#include <array>
#include <tuple>

// the Vulkan image of a texture and of all its views
struct AnaImage {
	VkImage image = VK_NULL_HANDLE;
	VkDeviceMemory mem = VK_NULL_HANDLE;
	VkFormat vkFormat = VK_FORMAT_UNDEFINED;
	const AnaFormat *fmt = nullptr;
	VkImageAspectFlags aspects = 0;
	VkImageUsageFlags usage = 0;
	VkExtent3D extent{};
	uint32_t levels = 1, layers = 1, samples = 1;
	uint64_t bytes = 0;
	// IOSurface textures
	IOSurfaceRef surface = nullptr;
	uint32_t plane = 0, lastSeed = 0;
	AnaAlloc readback;
	// the surface's own pages as a buffer (AnaVk::importHost), the plane at pagesOff: contents go up and back on the GPU
	AnaAlloc pages;
	uint64_t pagesOff = 0;
	bool pagesTried = false;
	uint64_t lastUse = 0; // keepSurfaceImage
	std::mutex surfaceLock;
	// the picture's linear copy in video memory, which the display shows instead of the surface's pages (twin.h). While
	// twinSet the pages are stale. noTwin: somebody else reads the pages
	AnaAlloc twin;
	// twinLost: the driver gave the twin up and shows nothing of this surface until it hears that the pages are right again
	bool twinSet = false, noTwin = false, twinLost = false;
	// a linear texture's image (gRecycle): goes back to texture.mm's pool instead of being destroyed
	bool recycle = false;
	uint32_t createFlags = 0;
	uint64_t clearedBy = 0; // the submission that clears it (AnaVk::later): the image outlives it
	~AnaImage();
};

@interface AnaTexture : AnaObject <MTLTexture>
- (instancetype)initWithDevice:(AnaDevice *)d descriptor:(MTLTextureDescriptor *)desc surface:(IOSurfaceRef)surf plane:(NSUInteger)plane;
- (instancetype)initLinearWithDevice:(AnaDevice *)d descriptor:(MTLTextureDescriptor *)desc; // over a buffer: image may be recycled
- (std::shared_ptr<AnaImage>)img;
- (const AnaFormat *)format;
- (uint32_t)baseLevel;
- (uint32_t)baseLayer;
- (VkImageView)attachmentView:(uint32_t)level layer:(uint32_t)layer;
- (uint32_t)sampledSlot; // bindless indices (0: none, the null descriptor)
- (uint32_t)storageSlot;
- (uint32_t)loopSlot; // sampledSlot's view for a pass that also renders to the image (feedback loop layout)
- (BOOL)hasSurface;
- (void)setAnaFramebufferOnly:(BOOL)f;
// staging: reserves n bytes of the command buffer's upload memory, returns their CPU address (and buffer/offset)
- (void)uploadSurfaceIn:(VkCommandBuffer)cb staging:(uint8_t *(^)(size_t, VkBuffer *, uint64_t *))upload;
// a 2D texture over an MTLBuffer's bytes (newTextureWithDescriptor:offset:bytesPerRow:): an image of its own, filled
// from the buffer before each command buffer that uses it and copied back after one that writes it (hasSurface)
- (void)setLinearBuffer:(AnaBuffer *)b offset:(NSUInteger)off bytesPerRow:(NSUInteger)bpr;
- (dispatch_block_t)readbackSurfaceIn:(VkCommandBuffer)cb;
@end

// a texture buffer (MTLTextureTypeTextureBuffer): a VkBufferView over an MTLBuffer's memory, read through binding 3
// (uniform texel buffers) and written through binding 4 (storage texel buffers) of the bindless set (03 §10.9)
@interface AnaBufferTexture : AnaTexture
- (instancetype)initWithDevice:(AnaDevice *)d buffer:(AnaBuffer *)b offset:(NSUInteger)off bytesPerRow:(NSUInteger)bpr
                    descriptor:(MTLTextureDescriptor *)desc;
@end

@interface AnaSamplerState : AnaObject <MTLSamplerState>
- (instancetype)initWithDevice:(AnaDevice *)d descriptor:(MTLSamplerDescriptor *)desc;
- (uint32_t)slot;
- (uint32_t)slotWithLodMin:(float)lo max:(float)hi; // per-binding LOD clamps (setSamplerState:lodMinClamp:lodMaxClamp:)
@end

NSArray *anaConstSamplers(AnaDevice *d, const air2spv::KernelInfo &info, std::vector<uint32_t> &slots); // render.mm

@interface AnaDepthStencilState : AnaObject <MTLDepthStencilState>
- (instancetype)initWithDevice:(AnaDevice *)d descriptor:(MTLDepthStencilDescriptor *)desc;
@property(nonatomic, readonly) BOOL depthWrite;
@property(nonatomic, readonly) MTLCompareFunction depthCompare;
@property(nonatomic, readonly) MTLStencilDescriptor *front, *back; // nil: stencil off on that side
@end

struct AnaRenderVariantKey {
	int topologyClass = 3;      // VkPrimitiveTopology of the class (point list, line list, triangle list)
	int fill = 0;               // MTLTriangleFillMode
	int depthClamp = 0;         // MTLDepthClipMode
	// the pass's attachment formats (VkFormat; 0 = none): Vulkan needs the pipeline's to match them, Metal draws a state
	// whose formats name attachments the pass lacks with those outputs dropped (R4.7.46)
	std::array<int, 8> color{};
	int depth = 0, stencil = 0;
	bool operator<(const AnaRenderVariantKey &o) const
	{
		return std::tie(topologyClass, fill, depthClamp, color, depth, stencil) <
		       std::tie(o.topologyClass, o.fill, o.depthClamp, o.color, o.depth, o.stencil);
	}
};

@interface AnaRenderPipeline : AnaObject <MTLRenderPipelineState>
- (instancetype)initWithDevice:(AnaDevice *)d descriptor:(MTLRenderPipelineDescriptor *)desc error:(NSError **)error;
- (VkPipeline)variant:(const AnaRenderVariantKey &)key;
@property(nonatomic, readonly) air2spv::KernelInfo vsInfo, fsInfo;
@property(nonatomic, readonly) AnaMemRef vsConst, fsConst;
- (const std::vector<uint32_t> &)sampledIndices:(int)stage; // the texture indices the vertex (0) / fragment (1) function has
- (uint32_t)fetchedTargets; // [[color(n)]] the fragment function reads (bit n)
- (BOOL)dynamicStrides;      // vertex layouts with MTLBufferLayoutStrideDynamic: strides bound per draw
- (uint32_t)staticStrideOf:(uint32_t)binding; // UINT32_MAX for a dynamic one
// the Metal buffer indices the pipeline's vertex input reads (Vulkan binding = Metal index)
@property(nonatomic, readonly) std::vector<uint32_t> vertexBindings;
@property(nonatomic, readonly) MTLPixelFormat depthFormat, stencilFormat;
@property(nonatomic, readonly) BOOL rasterizes;
@end
