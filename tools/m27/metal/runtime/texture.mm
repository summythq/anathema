// SPDX-License-Identifier: MIT
// texture.mm: MTLTexture on a VkImage (spec 04 §4.4, §4.11). Every image lives in VK_IMAGE_LAYOUT_GENERAL from its
// creation on, so encoders never track layouts (barriers at encoder boundaries order the accesses). Views share
// the image. IOSurface textures (CAMetalLayer drawables, T2-G1) are a device image plus the surface: the CPU
// contents go up before the first use after they changed (seed), and the image comes back into the surface when a
// command buffer that wrote it completes, before its completed handlers (R4.11.3). Where the driver takes the
// surface's own pages (AnaVk::importHost) both copies are the GPU's; elsewhere (Venus) they go through the processor.
#import "texture.h"
#import "encoders.h"
#include "twin.h"
#include "calltimes.h"
#include <algorithm>

// linear textures over a buffer come and go with their buffers, one or two per command buffer while WindowServer
// scrolls a window; a new image cost a vkCreateImage, an allocation and a clear that waits for the queue (all the GPU
// work before it). Their images are kept by shape and handed out again. A kept image is in GENERAL already and is
// filled from the buffer before every use (uploadSurfaceIn), so nothing of its old contents shows.
struct RecImage {
	VkImage image;
	VkDeviceMemory mem;
	uint64_t bytes;
};
using RecKey = std::tuple<int, uint32_t, uint32_t, uint32_t, uint32_t>; // vk format, usage, create flags, width, height
static std::mutex gRecImagesLock;
static std::multimap<RecKey, RecImage> gRecImages;
static uint64_t gRecImageBytes;
static constexpr uint64_t kRecImageMax = 128ull << 20;
static std::atomic<uint32_t> gRecImageMade{0}, gRecImageReused{0};

static int anaStepClear()
{
	static const int id = anaStepId("texture: clear");
	return id;
}

static RecKey recKey(const AnaImage *im)
{
	return {(int)im->vkFormat, im->usage, im->createFlags, im->extent.width, im->extent.height};
}

AnaImage::~AnaImage()
{
	ANA_STEP("texture: image destroyed or kept");
	AnaVk *vk = AnaVk::get();
	if (clearedBy && vk->completed() < clearedBy) vk->wait(clearedBy);
	if (recycle && image && mem && !surface) {
		std::lock_guard<std::mutex> g(gRecImagesLock);
		if (gRecImageBytes + bytes <= kRecImageMax) {
			gRecImages.insert({recKey(this), {image, mem, bytes}});
			gRecImageBytes += bytes;
			image = VK_NULL_HANDLE;
			mem = VK_NULL_HANDLE;
		}
	}
	if (image) vk->vkDestroyImage(vk->dev, image, nullptr);
	if (mem) vk->vkFreeMemory(vk->dev, mem, nullptr);
	if (readback.buf) vk->free(readback);
	if (twin.buf) vk->free(twin);
	if (pages.buf) vk->free(pages);
	if (surface) CFRelease(surface);
}

static VkImageViewType viewTypeOf(MTLTextureType t)
{
	switch (t) {
	case MTLTextureType1D: return VK_IMAGE_VIEW_TYPE_1D;
	case MTLTextureType1DArray: return VK_IMAGE_VIEW_TYPE_1D_ARRAY;
	case MTLTextureType2DArray:
	case MTLTextureType2DMultisampleArray: return VK_IMAGE_VIEW_TYPE_2D_ARRAY;
	case MTLTextureTypeCube: return VK_IMAGE_VIEW_TYPE_CUBE;
	case MTLTextureTypeCubeArray: return VK_IMAGE_VIEW_TYPE_CUBE_ARRAY;
	case MTLTextureType3D: return VK_IMAGE_VIEW_TYPE_3D;
	default: return VK_IMAGE_VIEW_TYPE_2D;
	}
}

static VkImageAspectFlags aspectsOf(const AnaFormat *f)
{
	VkImageAspectFlags a = 0;
	if (f->depth) a |= VK_IMAGE_ASPECT_DEPTH_BIT;
	if (f->stencil) a |= VK_IMAGE_ASPECT_STENCIL_BIT;
	return a ? a : VK_IMAGE_ASPECT_COLOR_BIT;
}

static VkComponentSwizzle swz(MTLTextureSwizzle s)
{
	switch (s) {
	case MTLTextureSwizzleZero: return VK_COMPONENT_SWIZZLE_ZERO;
	case MTLTextureSwizzleOne: return VK_COMPONENT_SWIZZLE_ONE;
	case MTLTextureSwizzleRed: return VK_COMPONENT_SWIZZLE_R;
	case MTLTextureSwizzleGreen: return VK_COMPONENT_SWIZZLE_G;
	case MTLTextureSwizzleBlue: return VK_COMPONENT_SWIZZLE_B;
	default: return VK_COMPONENT_SWIZZLE_A;
	}
}

static std::mutex gSurfaceImagesLock;
static std::map<std::tuple<uint32_t, uint32_t, int, uint32_t, NSUInteger, NSUInteger, NSUInteger>, std::weak_ptr<AnaImage>> gSurfaceImages;

// Images of surfaces that were wrapped a moment ago stay: WindowServer and CoreAnimation make a new texture of the same few surfaces
// for every frame, and an image with its memory and its pages costs a dozen calls into the kernel. Gone two seconds after the last
// use, or when they come to more than kKeepMax.
static constexpr uint64_t kKeepNs = 2000000000ull, kKeepMax = 256ull << 20;
static std::mutex gKeepLock;
static std::vector<std::shared_ptr<AnaImage>> gKept; // oldest use first
static uint64_t gKeptBytes;
static bool gKeepTimer;

static void dropKept() // with gKeepLock held by nobody: images are destroyed outside it
{
	std::vector<std::shared_ptr<AnaImage>> gone;
	std::lock_guard<std::mutex> g(gKeepLock);
	const uint64_t now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
	size_t n = 0;
	while (n < gKept.size() && (gKeptBytes > kKeepMax || now - gKept[n]->lastUse > kKeepNs)) gKeptBytes -= gKept[n++]->bytes;
	gone.assign(gKept.begin(), gKept.begin() + (long)n);
	gKept.erase(gKept.begin(), gKept.begin() + (long)n);
	if (!gKept.empty() && !gKeepTimer) {
		gKeepTimer = true;
		dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)kKeepNs + 100000000), dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
			{
				std::lock_guard<std::mutex> g2(gKeepLock);
				gKeepTimer = false;
			}
			dropKept();
		});
	}
}

// a surface's images that nothing but this list holds
static void forgetKept(IOSurfaceID sid, uint32_t plane)
{
	std::vector<std::shared_ptr<AnaImage>> gone; // destroyed after the lock is let go
	std::lock_guard<std::mutex> g(gKeepLock);
	for (size_t i = 0; i < gKept.size();)
		if (gKept[i].use_count() == 1 && IOSurfaceGetID(gKept[i]->surface) == sid && gKept[i]->plane == plane) {
			gKeptBytes -= gKept[i]->bytes;
			gone.push_back(gKept[i]);
			gKept.erase(gKept.begin() + (long)i);
		} else
			i++;
}

static void keepSurfaceImage(const std::shared_ptr<AnaImage> &im)
{
	{
		std::lock_guard<std::mutex> g(gKeepLock);
		auto it = std::find(gKept.begin(), gKept.end(), im);
		if (it != gKept.end())
			gKept.erase(it);
		else
			gKeptBytes += im->bytes;
		im->lastUse = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
		gKept.push_back(im);
	}
	dropKept();
}

// ---- surfaces the display shows from video memory (twin.h) ----
// Their images are kept: the pages no longer have the picture, so a texture made later must find the image. At most
// kTwinMax; the one written longest ago gives way, after its picture went back into the pages.
static const size_t kTwinMax = 4;
static std::mutex gTwinLock;
static std::vector<std::shared_ptr<AnaImage>> gTwinned;

// the pages hold the picture again. With the image's surfaceLock held.
static void untwin(AnaImage *im, const char *why)
{
	AnaVk *vk = AnaVk::get();
	uint32_t w = im->extent.width, h = im->extent.height;
	size_t row = (size_t)w * im->fmt->bytes;
	if (!im->twinSet) return;
	if (im->readback.buf || vk->alloc(row * h, true, im->readback)) {
		vk->immediate([&](VkCommandBuffer cb) {
			VkMemoryBarrier mb{VK_STRUCTURE_TYPE_MEMORY_BARRIER, nullptr, VK_ACCESS_MEMORY_WRITE_BIT, VK_ACCESS_TRANSFER_READ_BIT};
			vk->vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 1, &mb, 0, nullptr, 0, nullptr);
			VkBufferImageCopy c{};
			c.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
			c.imageExtent = {w, h, 1};
			vk->vkCmdCopyImageToBuffer(cb, im->image, VK_IMAGE_LAYOUT_GENERAL, im->readback.buf, 1, &c);
		});
		IOSurfaceLock(im->surface, 0, nullptr);
		uint8_t *base = (uint8_t *)IOSurfaceGetBaseAddressOfPlane(im->surface, im->plane);
		size_t pitch = IOSurfaceGetBytesPerRowOfPlane(im->surface, im->plane);
		for (uint32_t y = 0; base && y < h; y++)
			memcpy(base + y * pitch, (const uint8_t *)im->readback.map + y * row, row);
		IOSurfaceUnlock(im->surface, 0, nullptr);
		im->lastSeed = IOSurfaceGetSeed(im->surface);
	}
	anaTwinClear(IOSurfaceGetID(im->surface));
	im->twinSet = false;
	anaLog("surface %u: no longer shown from video memory (%s)", IOSurfaceGetID(im->surface), why);
}

// the image has a twin now: keep it, and let the oldest go when there are too many
static void keepTwinned(const std::shared_ptr<AnaImage> &im)
{
	std::shared_ptr<AnaImage> old;
	{
		std::lock_guard<std::mutex> g(gTwinLock);
		auto it = std::find(gTwinned.begin(), gTwinned.end(), im);
		if (it != gTwinned.end()) gTwinned.erase(it);
		gTwinned.push_back(im);
		if (gTwinned.size() > kTwinMax) {
			old = gTwinned.front();
			gTwinned.erase(gTwinned.begin());
		}
	}
	if (old) {
		std::lock_guard<std::mutex> g(old->surfaceLock);
		untwin(old.get(), "others are shown");
	}
}

// the surface's pages as a buffer the GPU copies from and to, with the copy that covers the plane; false: through the processor
static bool surfacePages(AnaImage *im, VkBufferImageCopy *c)
{
	const size_t pitch = IOSurfaceGetBytesPerRowOfPlane(im->surface, im->plane);
	if (!im->pagesTried) {
		im->pagesTried = true;
		const void *base = IOSurfaceGetBaseAddressOfPlane(im->surface, im->plane);
		if (base && pitch >= (size_t)im->extent.width * im->fmt->bytes && !(pitch % im->fmt->bytes) &&
		    AnaVk::get()->importHost(base, pitch * im->extent.height, im->pages, &im->pagesOff) && im->pagesOff % std::max<uint32_t>(4, im->fmt->bytes))
			AnaVk::get()->free(im->pages);
	}
	if (!im->pages.buf) return false;
	*c = {};
	c->bufferOffset = im->pagesOff;
	c->bufferRowLength = (uint32_t)(pitch / im->fmt->bytes);
	c->imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
	c->imageExtent = {im->extent.width, im->extent.height, 1};
	return true;
}

@implementation AnaTexture {
	std::shared_ptr<AnaImage> _img;
	MTLTextureType _type;
	MTLPixelFormat _pf;
	const AnaFormat *_fmt;
	NSUInteger _width, _height, _depth, _levels, _arrayLength, _samples;
	NSUInteger _baseLevel, _baseLayer, _layers; // the view's part of the image (layers: cube faces counted)
	MTLTextureUsage _usage;
	MTLResourceOptions _options;
	MTLTextureSwizzleChannels _swizzle;
	AnaTexture *_parent;
	VkImageView _sampledView, _storageView;
	uint32_t _sampledSlot, _storageSlot;
	uint32_t _loopSlot; // 0: not made yet
	std::mutex _viewLock;
	std::map<std::pair<uint32_t, uint32_t>, VkImageView> _attachViews; // (level, layer) -> single-subresource view
	BOOL _framebufferOnly;
	AnaBuffer *_linearBuf; // linear texture over a buffer
	NSUInteger _linearOff, _linearBpr;
	BOOL _linearInit; // made by initLinearWithDevice with gRecycle: its image may come from the pool and goes back to it
}

- (instancetype)initLinearWithDevice:(AnaDevice *)d descriptor:(MTLTextureDescriptor *)desc
{
	_linearInit = gRecycle;
	return [self initWithDevice:d descriptor:desc surface:nullptr plane:0];
}

- (instancetype)initWithDevice:(AnaDevice *)d descriptor:(MTLTextureDescriptor *)desc surface:(IOSurfaceRef)surf plane:(NSUInteger)plane
{
	if (!(self = [super initWithDevice:d]))
		return nil;
	AnaVk *vk = d.vk;
	_type = desc.textureType;
	_pf = desc.pixelFormat;
	_fmt = anaFormat(_pf);
	if (!_fmt) {
		anaLog("newTexture: pixel format %lu is not supported (%s)", (unsigned long)_pf, getprogname());
		return nil;
	}
	_width = desc.width;
	_height = desc.height;
	_depth = desc.depth;
	_levels = desc.mipmapLevelCount;
	_arrayLength = desc.arrayLength;
	_samples = desc.sampleCount;
	_usage = desc.usage;
	_swizzle = desc.swizzle;
	_options = desc.resourceOptions;
	_sampledSlot = _storageSlot = UINT32_MAX;
	// refuse where Metal refuses (R4.4.2)
	if (!_width || !_height || !_depth || !_levels || !_arrayLength || _arrayLength > 2048 || !_samples) {
		anaLog("newTexture: invalid extent/levels/array length");
		return nil;
	}
	NSUInteger maxDim = MAX(_width, MAX(_height, _type == MTLTextureType3D ? _depth : 1));
	NSUInteger maxLevels = 1;
	while (maxDim >> maxLevels) maxLevels++;
	if (_levels > maxLevels) {
		anaLog("newTexture: %lu levels for %lu texels", (unsigned long)_levels, (unsigned long)maxDim);
		return nil;
	}
	if ((_type == MTLTextureTypeCube || _type == MTLTextureTypeCubeArray) && _width != _height) {
		anaLog("newTexture: cube not square");
		return nil;
	}
	auto img = std::make_shared<AnaImage>();
	img->fmt = _fmt;
	img->vkFormat = _fmt->vk;
	img->aspects = aspectsOf(_fmt);
	bool cube = _type == MTLTextureTypeCube || _type == MTLTextureTypeCubeArray;
	uint32_t layers = (uint32_t)(_type == MTLTextureType3D ? 1 : _arrayLength * (cube ? 6 : 1));
	if (_type == MTLTextureType1D || _type == MTLTextureType2D || _type == MTLTextureType2DMultisample || _type == MTLTextureType3D)
		layers = cube ? 6 : 1;
	img->layers = layers;
	img->levels = (uint32_t)_levels;
	img->samples = (uint32_t)_samples;
	img->extent = {(uint32_t)_width, (uint32_t)_height, (uint32_t)(_type == MTLTextureType3D ? _depth : 1)};
	_baseLevel = 0;
	_baseLayer = 0;
	_layers = layers;

	VkFormatProperties fp{};
	{
		ANA_STEP("texture: vkGetPhysicalDeviceFormatProperties");
		vk->vkGetPhysicalDeviceFormatProperties(vk->phys, _fmt->vk, &fp);
	}
	VkFormatFeatureFlags ff = fp.optimalTilingFeatures;
	if (!ff) {
		anaLog("newTexture: %s cannot hold pixel format %lu", vk->props.deviceName, (unsigned long)_pf);
		return nil;
	}
	// usage (R4.4.3): Unknown = everything the format allows; transfers always
	VkImageUsageFlags u = VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
	// an IOSurface's image is shared by every texture that wraps the surface (below), whatever usage each asks for:
	// it gets all the format allows. Keyed per usage before, a render target and a shader-read wrap of the same
	// display surface (CompositorMetal vs CoreDisplay) were two images whose write-backs overwrote each other's
	// frames (black and partial frames on the display pipe, results/blackpages-1)
	bool wantAll = _usage == MTLTextureUsageUnknown || surf;
	if ((wantAll || (_usage & MTLTextureUsageShaderRead)) && (ff & VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT))
		u |= VK_IMAGE_USAGE_SAMPLED_BIT;
	if ((wantAll || (_usage & (MTLTextureUsageShaderWrite | MTLTextureUsageShaderAtomic))) && (ff & VK_FORMAT_FEATURE_STORAGE_IMAGE_BIT) && _samples == 1)
		u |= VK_IMAGE_USAGE_STORAGE_BIT;
	if (wantAll || (_usage & MTLTextureUsageRenderTarget)) {
		if ((_fmt->depth || _fmt->stencil) && (ff & VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT))
			u |= VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT;
		else if (!_fmt->depth && !_fmt->stencil && (ff & VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BIT))
			u |= VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | (vk->localRead ? VK_IMAGE_USAGE_INPUT_ATTACHMENT_BIT : 0); // framebuffer fetch
	}
	// a pass may sample its own target (R4.8: with textureBarrier); without this usage NVIDIA reads stale tiles
	if (vk->feedbackLoop && (u & VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT) && (u & VK_IMAGE_USAGE_SAMPLED_BIT))
		u |= VK_IMAGE_USAGE_ATTACHMENT_FEEDBACK_LOOP_BIT_EXT;
	if ((_usage & MTLTextureUsageShaderWrite) && !(u & VK_IMAGE_USAGE_STORAGE_BIT))
		anaLog("newTexture: pixel format %lu has no shader writes on this device", (unsigned long)_pf);
	img->usage = u;
	// an IOSurface wrapped again (CoreAnimation and WindowServer make a new texture per use) shares the image the
	// earlier texture made: no new VkImage, no clear-and-wait, and the surface's seed is tracked once
	std::tuple<uint32_t, uint32_t, int, uint32_t, NSUInteger, NSUInteger, NSUInteger> skey;
	if (surf) {
		std::shared_ptr<AnaImage> hit; // kept outside the lock
		skey = {IOSurfaceGetID(surf), (uint32_t)plane, (int)_fmt->vk, (uint32_t)u, _width, _height, _levels};
		std::unique_lock<std::mutex> g(gSurfaceImagesLock);
		auto it = gSurfaceImages.find(skey);
		if (it != gSurfaceImages.end()) hit = it->second.lock();
		if (hit) {
			g.unlock();
			_img = hit;
			keepSurfaceImage(hit);
			return self;
		}
		if (anaTwinUsable()) // a second image ends the first one's twin (below): not for one that is only kept
			forgetKept(IOSurfaceGetID(surf), (uint32_t)plane);
		// another live image of the same surface under a different key (format, size, levels): they do not see each
		// other's GPU writes until a write-back and re-upload; worth knowing when a client does that
		for (auto &e : gSurfaceImages)
			if (std::get<0>(e.first) == IOSurfaceGetID(surf) && std::get<1>(e.first) == (uint32_t)plane && !e.second.expired()) {
				anaLog("IOSurface %u: a second image (vk format %d, %lux%lu, %lu levels) besides (vk format %d, %lux%lu)", IOSurfaceGetID(surf),
				       (int)_fmt->vk, (unsigned long)_width, (unsigned long)_height, (unsigned long)_levels, std::get<2>(e.first),
				       (unsigned long)std::get<4>(e.first), (unsigned long)std::get<5>(e.first));
				if (auto other = e.second.lock()) { // the new image is filled from the pages: they must be right, and stay so
					std::lock_guard<std::mutex> o(other->surfaceLock);
					untwin(other.get(), "a second image reads it");
					other->noTwin = true;
				}
				img->noTwin = true;
				break;
			}
	}
	VkImageCreateInfo ii{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
	VkImageFormatListCreateInfo fl{VK_STRUCTURE_TYPE_IMAGE_FORMAT_LIST_CREATE_INFO};
	VkFormat list[2] = {_fmt->vk, VK_FORMAT_UNDEFINED};
	if (_usage & MTLTextureUsagePixelFormatView)
		ii.flags |= VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT;
	else if (_fmt->sibling != MTLPixelFormatInvalid && anaFormat(_fmt->sibling)) {
		// sRGB <-> linear views are allowed without PixelFormatView (R4.4.4)
		list[1] = anaFormat(_fmt->sibling)->vk;
		fl.viewFormatCount = 2;
		fl.pViewFormats = list;
		ii.pNext = &fl;
		ii.flags |= VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT;
	}
	if (cube)
		ii.flags |= VK_IMAGE_CREATE_CUBE_COMPATIBLE_BIT;
	if (_type == MTLTextureType3D && (u & VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT))
		ii.flags |= VK_IMAGE_CREATE_2D_ARRAY_COMPATIBLE_BIT; // a slice of a 3D texture as a render target
	ii.imageType = _type == MTLTextureType3D ? VK_IMAGE_TYPE_3D
	             : (_type == MTLTextureType1D || _type == MTLTextureType1DArray) ? VK_IMAGE_TYPE_1D : VK_IMAGE_TYPE_2D;
	ii.format = _fmt->vk;
	ii.extent = img->extent;
	ii.mipLevels = img->levels;
	ii.arrayLayers = layers;
	ii.samples = (VkSampleCountFlagBits)_samples;
	ii.tiling = VK_IMAGE_TILING_OPTIMAL;
	ii.usage = u;
	ii.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
	bool reused = false;
	if (_linearInit && !surf && img->levels == 1 && img->layers == 1 && img->samples == 1 && img->extent.depth == 1) {
		img->recycle = true;
		img->createFlags = (uint32_t)ii.flags;
		std::lock_guard<std::mutex> g(gRecImagesLock);
		auto it = gRecImages.find(recKey(img.get()));
		if (it != gRecImages.end()) {
			img->image = it->second.image;
			img->mem = it->second.mem;
			img->bytes = it->second.bytes;
			gRecImageBytes -= it->second.bytes;
			gRecImages.erase(it);
			reused = true;
		}
	}
	if (img->recycle) {
		const uint32_t k = reused ? ++gRecImageReused : ++gRecImageMade;
		if (!reused && (k & (k - 1)) == 0) // 1, 2, 4, ...: a pool that does not fit the client shows here
			anaLog("linear texture images: %u made, %u used again (%llu KiB kept)", k, gRecImageReused.load(),
			       (unsigned long long)(gRecImageBytes >> 10));
	}
	if (!reused) {
		bool created;
		{
			ANA_STEP("texture: vkCreateImage");
			created = vk->vkCreateImage(vk->dev, &ii, nullptr, &img->image) == VK_SUCCESS;
		}
		if (!created) {
			anaLog("newTexture: vkCreateImage failed (%lux%lux%lu format %lu, %lu samples)", (unsigned long)_width, (unsigned long)_height,
			       (unsigned long)_depth, (unsigned long)_pf, (unsigned long)_samples);
			return nil;
		}
		VkMemoryRequirements req;
		{
			ANA_STEP("texture: vkGetImageMemoryRequirements");
			vk->vkGetImageMemoryRequirements(vk->dev, img->image, &req);
		}
		int type = -1;
		for (uint32_t i = 0; i < vk->memProps.memoryTypeCount; i++)
			if ((req.memoryTypeBits & (1u << i)) && (vk->memProps.memoryTypes[i].propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)) {
				type = (int)i;
				break;
			}
		for (uint32_t i = 0; type < 0 && i < vk->memProps.memoryTypeCount; i++)
			if (req.memoryTypeBits & (1u << i))
				type = (int)i;
		VkMemoryAllocateInfo mai{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
		mai.allocationSize = req.size;
		mai.memoryTypeIndex = (uint32_t)type;
		bool got;
		{
			ANA_STEP("texture: vkAllocateMemory");
			got = vk->vkAllocateMemory(vk->dev, &mai, nullptr, &img->mem) == VK_SUCCESS;
		}
		if (!got) {
			anaLog("newTexture: out of memory (%llu bytes)", (unsigned long long)req.size);
			return nil;
		}
		vk->vkBindImageMemory(vk->dev, img->image, img->mem, 0);
		img->bytes = req.size;
	}
	if (surf) {
		img->surface = (IOSurfaceRef)CFRetain(surf);
		img->plane = (uint32_t)plane;
		img->lastSeed = UINT32_MAX; // the surface's contents go up at the first use
	}
	VkImage image = img->image;
	VkImageAspectFlags asp = img->aspects;
	// one layout for the image's whole life; new textures read as zero (deterministic, like new buffers). Not waited for: whatever
	// uses the image is submitted later. A reused one is in that layout already and is overwritten from its buffer before any use
	AnaStepTimer clearStep(anaStepClear());
	if (!reused) img->clearedBy = vk->later([&](VkCommandBuffer cb) {
		VkImageMemoryBarrier b{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
		b.dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
		b.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
		b.newLayout = VK_IMAGE_LAYOUT_GENERAL;
		b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
		b.image = image;
		b.subresourceRange = {asp, 0, VK_REMAINING_MIP_LEVELS, 0, VK_REMAINING_ARRAY_LAYERS};
		vk->vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, nullptr, 0, nullptr, 1, &b);
		VkImageSubresourceRange r{asp, 0, VK_REMAINING_MIP_LEVELS, 0, VK_REMAINING_ARRAY_LAYERS};
		if (asp & VK_IMAGE_ASPECT_COLOR_BIT) {
			VkClearColorValue z{};
			vk->vkCmdClearColorImage(cb, image, VK_IMAGE_LAYOUT_GENERAL, &z, 1, &r);
		} else {
			VkClearDepthStencilValue z{};
			vk->vkCmdClearDepthStencilImage(cb, image, VK_IMAGE_LAYOUT_GENERAL, &z, 1, &r);
		}
		VkMemoryBarrier mb{VK_STRUCTURE_TYPE_MEMORY_BARRIER, nullptr, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT};
		vk->vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0, 1, &mb, 0, nullptr, 0, nullptr);
	});
	_img = img;
	if (surf) {
		std::lock_guard<std::mutex> g(gSurfaceImagesLock);
		for (auto it = gSurfaceImages.begin(); it != gSurfaceImages.end();) // drop the dead ones as we go
			it = it->second.expired() ? gSurfaceImages.erase(it) : std::next(it);
		gSurfaceImages[skey] = img;
	}
	if (surf) keepSurfaceImage(img);
	return self;
}

- (instancetype)initViewOf:(AnaTexture *)parent format:(MTLPixelFormat)pf type:(MTLTextureType)type levels:(NSRange)levels
                    slices:(NSRange)slices swizzle:(MTLTextureSwizzleChannels)sw
{
	if (!(self = [super initWithDevice:parent.anaDevice]))
		return nil;
	_fmt = anaFormat(pf);
	if (!_fmt) {
		anaLog("newTextureView: pixel format %lu is not supported", (unsigned long)pf);
		return nil;
	}
	_img = parent->_img;
	_parent = parent;
	_type = type;
	_pf = pf;
	_baseLevel = parent->_baseLevel + levels.location;
	_levels = levels.length;
	bool cube = type == MTLTextureTypeCube || type == MTLTextureTypeCubeArray;
	_baseLayer = parent->_baseLayer + slices.location * (parent->_type == MTLTextureTypeCube || parent->_type == MTLTextureTypeCubeArray ? 1 : 1);
	_layers = slices.length;
	_arrayLength = cube ? std::max<NSUInteger>(1, slices.length / 6) : slices.length;
	_width = std::max<NSUInteger>(1, parent->_width >> levels.location);
	_height = std::max<NSUInteger>(1, parent->_height >> levels.location);
	_depth = std::max<NSUInteger>(1, parent->_depth >> levels.location);
	_samples = parent->_samples;
	_usage = parent->_usage;
	_options = parent->_options;
	_swizzle = sw;
	_sampledSlot = _storageSlot = UINT32_MAX;
	return self;
}

- (void)dealloc
{
	AnaVk *vk = AnaVk::get();
	vk->giveSlot(0, _sampledSlot);
	vk->giveSlot(1, _storageSlot);
	vk->giveSlot(0, _loopSlot);
	if (_sampledView) vk->vkDestroyImageView(vk->dev, _sampledView, nullptr);
	if (_storageView) vk->vkDestroyImageView(vk->dev, _storageView, nullptr);
	for (auto &v : _attachViews)
		vk->vkDestroyImageView(vk->dev, v.second, nullptr);
}

- (std::shared_ptr<AnaImage>)img { return _img; }
- (const AnaFormat *)format { return _fmt; }
- (uint32_t)baseLevel { return (uint32_t)_baseLevel; }
- (uint32_t)baseLayer { return (uint32_t)_baseLayer; }

- (VkImageView)makeView:(VkImageViewType)vt format:(VkFormat)f aspects:(VkImageAspectFlags)asp levels:(uint32_t)l0 count:(uint32_t)nl
                 layers:(uint32_t)s0 count:(uint32_t)ns mapping:(VkComponentMapping)cm usage:(VkImageUsageFlags)usage
{
	AnaVk *vk = self.anaDevice.vk;
	VkImageViewUsageCreateInfo uci{VK_STRUCTURE_TYPE_IMAGE_VIEW_USAGE_CREATE_INFO};
	uci.usage = usage & _img->usage;
	VkImageViewCreateInfo vi{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, &uci};
	vi.image = _img->image;
	vi.viewType = vt;
	vi.format = f;
	vi.components = cm;
	vi.subresourceRange = {asp, l0, nl, s0, ns};
	VkImageView v = VK_NULL_HANDLE;
	if (vk->vkCreateImageView(vk->dev, &vi, nullptr, &v) != VK_SUCCESS)
		anaLog("vkCreateImageView failed (format %d, type %d)", f, vt);
	return v;
}

// a single level and layer, for render attachments and resolves
- (VkImageView)attachmentView:(uint32_t)level layer:(uint32_t)layer
{
	std::lock_guard<std::mutex> g(_viewLock);
	auto key = std::make_pair(level, layer);
	auto it = _attachViews.find(key);
	if (it != _attachViews.end())
		return it->second;
	VkImageAspectFlags asp = _fmt->depth || _fmt->stencil ? _img->aspects : VK_IMAGE_ASPECT_COLOR_BIT;
	VkImageView v = [self makeView:VK_IMAGE_VIEW_TYPE_2D format:_fmt->vk aspects:asp levels:(uint32_t)_baseLevel + level count:1
	                        layers:(uint32_t)_baseLayer + layer count:1 mapping:{} usage:VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT |
	                                                                     VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT |
	                                                                     VK_IMAGE_USAGE_INPUT_ATTACHMENT_BIT |
	                                                                     VK_IMAGE_USAGE_ATTACHMENT_FEEDBACK_LOOP_BIT_EXT];
	_attachViews[key] = v;
	return v;
}

// the bindless index of the sampled view (swizzle applied; depth reads (d, d, d, 1), R4.4.11)
- (uint32_t)sampledSlot
{
	std::lock_guard<std::mutex> g(_viewLock);
	if (_sampledSlot != UINT32_MAX || !(_img->usage & VK_IMAGE_USAGE_SAMPLED_BIT))
		return _sampledSlot == UINT32_MAX ? 0 : _sampledSlot;
	AnaVk *vk = self.anaDevice.vk;
	VkComponentMapping cm{swz(_swizzle.red), swz(_swizzle.green), swz(_swizzle.blue), swz(_swizzle.alpha)};
	VkImageAspectFlags asp = VK_IMAGE_ASPECT_COLOR_BIT;
	if (_pf == MTLPixelFormatA8Unorm) { // stored as R8: reads give (0, 0, 0, r), under the client's swizzle
		auto through = [&](VkComponentSwizzle s) {
			return s == VK_COMPONENT_SWIZZLE_ZERO || s == VK_COMPONENT_SWIZZLE_ONE ? s : s == VK_COMPONENT_SWIZZLE_A ? VK_COMPONENT_SWIZZLE_R : VK_COMPONENT_SWIZZLE_ZERO;
		};
		cm = {through(cm.r), through(cm.g), through(cm.b), through(cm.a)};
	}
	if (_fmt->depth || _fmt->stencil) {
		asp = _fmt->depth && _pf != MTLPixelFormatX32_Stencil8 ? VK_IMAGE_ASPECT_DEPTH_BIT : VK_IMAGE_ASPECT_STENCIL_BIT;
		auto through = [&](VkComponentSwizzle s) { // the client's swizzle over (d, d, d, 1)
			return s == VK_COMPONENT_SWIZZLE_ZERO || s == VK_COMPONENT_SWIZZLE_ONE ? s : s == VK_COMPONENT_SWIZZLE_A ? VK_COMPONENT_SWIZZLE_ONE : VK_COMPONENT_SWIZZLE_R;
		};
		cm = {through(cm.r), through(cm.g), through(cm.b), through(cm.a)};
	}
	_sampledView = [self makeView:viewTypeOf(_type) format:_fmt->vk aspects:asp levels:(uint32_t)_baseLevel count:(uint32_t)_levels
	                       layers:(uint32_t)_baseLayer count:(uint32_t)_layers mapping:cm usage:VK_IMAGE_USAGE_SAMPLED_BIT];
	if (_sampledView) {
		_sampledSlot = vk->takeSlot(0);
		vk->writeSlot(0, _sampledSlot, _sampledView, VK_NULL_HANDLE);
	}
	return _sampledSlot == UINT32_MAX ? 0 : _sampledSlot;
}

- (uint32_t)loopSlot
{
	uint32_t plain = self.sampledSlot;
	if (!plain || !(_img->usage & VK_IMAGE_USAGE_ATTACHMENT_FEEDBACK_LOOP_BIT_EXT))
		return plain;
	std::lock_guard<std::mutex> g(_viewLock);
	if (!_loopSlot) {
		AnaVk *vk = self.anaDevice.vk;
		uint32_t s = vk->takeSlot(0);
		if (s == UINT32_MAX) return plain;
		vk->writeSlot(0, s, _sampledView, VK_NULL_HANDLE, VK_IMAGE_LAYOUT_ATTACHMENT_FEEDBACK_LOOP_OPTIMAL_EXT);
		_loopSlot = s;
	}
	return _loopSlot;
}

- (uint32_t)storageSlot
{
	std::lock_guard<std::mutex> g(_viewLock);
	if (_storageSlot != UINT32_MAX || !(_img->usage & VK_IMAGE_USAGE_STORAGE_BIT))
		return _storageSlot == UINT32_MAX ? 0 : _storageSlot;
	AnaVk *vk = self.anaDevice.vk;
	VkImageViewType vt = viewTypeOf(_type);
	if (vt == VK_IMAGE_VIEW_TYPE_CUBE || vt == VK_IMAGE_VIEW_TYPE_CUBE_ARRAY)
		vt = VK_IMAGE_VIEW_TYPE_2D_ARRAY; // cube writes go through a 2D-array view (03 §10.7)
	_storageView = [self makeView:vt format:_fmt->vk aspects:VK_IMAGE_ASPECT_COLOR_BIT levels:(uint32_t)_baseLevel count:1
	                       layers:(uint32_t)_baseLayer count:(uint32_t)_layers mapping:{} usage:VK_IMAGE_USAGE_STORAGE_BIT];
	if (_storageView) {
		_storageSlot = vk->takeSlot(1);
		vk->writeSlot(1, _storageSlot, _storageView, VK_NULL_HANDLE);
	}
	return _storageSlot == UINT32_MAX ? 0 : _storageSlot;
}

// ---- MTLResource / MTLTexture properties ----
- (id<MTLDevice>)device { return self.anaDevice; }
- (MTLTextureType)textureType { return _type; }
- (MTLPixelFormat)pixelFormat { return _pf; }
- (NSUInteger)width { return _width; }
- (NSUInteger)height { return _height; }
- (NSUInteger)depth { return _depth; }
- (NSUInteger)mipmapLevelCount { return _levels; }
- (NSUInteger)sampleCount { return _samples; }
- (NSUInteger)arrayLength { return _arrayLength; }
- (MTLTextureUsage)usage { return _usage; }
- (BOOL)isShareable { return NO; }
- (BOOL)isFramebufferOnly { return _framebufferOnly; }
- (void)setAnaFramebufferOnly:(BOOL)f { _framebufferOnly = f; }
- (NSUInteger)firstMipmapInTail { return 0; }
- (NSUInteger)tailSizeInBytes { return 0; }
- (BOOL)isSparse { return NO; }
- (BOOL)allowGPUOptimizedContents { return YES; }
- (MTLTextureCompressionType)compressionType { return MTLTextureCompressionTypeLossless; }
- (MTLResourceID)gpuResourceID { MTLResourceID r; r._impl = ((uint64_t)self.sampledSlot << 32) | self.storageSlot; return r; }
- (id<MTLTexture>)rootResource { return _parent ? (id<MTLTexture>)_parent.rootResource : self; }
- (id<MTLTexture>)parentTexture { return _parent; }
- (NSUInteger)parentRelativeLevel { return _parent ? _baseLevel - _parent->_baseLevel : 0; }
- (NSUInteger)parentRelativeSlice { return _parent ? _baseLayer - _parent->_baseLayer : 0; }
- (id<MTLBuffer>)buffer { return nil; }
- (NSUInteger)bufferOffset { return 0; }
- (NSUInteger)bufferBytesPerRow { return 0; }
// texture buffers have no image (their storage is the MTLBuffer): no surface
- (IOSurfaceRef)iosurface { return _img ? _img->surface : nullptr; }
- (NSUInteger)iosurfacePlane { return _img ? _img->plane : 0; }
- (MTLTextureSwizzleChannels)swizzle { return _swizzle; }
- (MTLCPUCacheMode)cpuCacheMode { return (MTLCPUCacheMode)((_options & MTLResourceCPUCacheModeMask) >> MTLResourceCPUCacheModeShift); }
- (MTLStorageMode)storageMode { return (MTLStorageMode)((_options & MTLResourceStorageModeMask) >> MTLResourceStorageModeShift); }
- (MTLHazardTrackingMode)hazardTrackingMode { return MTLHazardTrackingModeTracked; }
- (MTLResourceOptions)resourceOptions { return _options; }
- (id<MTLHeap>)heap { return nil; }
- (NSUInteger)heapOffset { return 0; }
- (NSUInteger)allocatedSize { return (NSUInteger)_img->bytes; }
- (void)makeAliasable {}
- (BOOL)isAliasable { return NO; }
- (MTLPurgeableState)setPurgeableState:(MTLPurgeableState)state { return MTLPurgeableStateNonVolatile; }

// ---- views ----
- (id<MTLTexture>)newTextureViewWithPixelFormat:(MTLPixelFormat)pf
{
	return [[AnaTexture alloc] initViewOf:self format:pf type:_type levels:NSMakeRange(0, _levels) slices:NSMakeRange(0, _layers) swizzle:_swizzle];
}
- (id<MTLTexture>)newTextureViewWithPixelFormat:(MTLPixelFormat)pf textureType:(MTLTextureType)t levels:(NSRange)l slices:(NSRange)s
{
	bool cube = t == MTLTextureTypeCube || t == MTLTextureTypeCubeArray;
	bool parentCube = _type == MTLTextureTypeCube || _type == MTLTextureTypeCubeArray;
	// slices count cube faces when either side is a cube (a cube's slices are its faces)
	(void)cube;
	(void)parentCube;
	return [[AnaTexture alloc] initViewOf:self format:pf type:t levels:l slices:s swizzle:_swizzle];
}
- (id<MTLTexture>)newTextureViewWithPixelFormat:(MTLPixelFormat)pf textureType:(MTLTextureType)t levels:(NSRange)l slices:(NSRange)s
                                        swizzle:(MTLTextureSwizzleChannels)sw
{
	return [[AnaTexture alloc] initViewOf:self format:pf type:t levels:l slices:s swizzle:sw];
}
- (id<MTLTexture>)newTextureViewWithDescriptor:(MTLTextureViewDescriptor *)d
{
	return [[AnaTexture alloc] initViewOf:self format:d.pixelFormat type:d.textureType levels:d.levelRange slices:d.sliceRange swizzle:d.swizzle];
}

// ---- CPU access (R4.4.6): through a staging buffer, synchronously ----
- (BOOL)copyRegion:(MTLRegion)region level:(NSUInteger)level slice:(NSUInteger)slice bytes:(void *)bytes
       bytesPerRow:(NSUInteger)bpr bytesPerImage:(NSUInteger)bpi toImage:(BOOL)up
{
	AnaVk *vk = self.anaDevice.vk;
	NSUInteger tb = _fmt->bytes;
	NSUInteger rowBytes = region.size.width * tb;
	NSUInteger tight = rowBytes * region.size.height * region.size.depth;
	if (!tight)
		return YES;
	if (!bpi)
		bpi = bpr * region.size.height;
	AnaAlloc st;
	if (!vk->alloc(tight, true, st)) {
		anaLog("texture copy: no staging memory");
		return NO;
	}
	if (up)
		for (NSUInteger z = 0; z < region.size.depth; z++)
			for (NSUInteger y = 0; y < region.size.height; y++)
				memcpy((uint8_t *)st.map + (z * region.size.height + y) * rowBytes, (const uint8_t *)bytes + z * bpi + y * bpr, rowBytes);
	VkBufferImageCopy c{};
	VkImageAspectFlags asp = _img->aspects;
	if (asp == (VK_IMAGE_ASPECT_DEPTH_BIT | VK_IMAGE_ASPECT_STENCIL_BIT))
		asp = _pf == MTLPixelFormatX32_Stencil8 ? VK_IMAGE_ASPECT_STENCIL_BIT : VK_IMAGE_ASPECT_DEPTH_BIT;
	bool is3D = _type == MTLTextureType3D;
	c.imageSubresource = {asp, (uint32_t)(_baseLevel + level), (uint32_t)(_baseLayer + (is3D ? 0 : slice)), 1};
	c.imageOffset = {(int32_t)region.origin.x, (int32_t)region.origin.y, (int32_t)(is3D ? region.origin.z : 0)};
	c.imageExtent = {(uint32_t)region.size.width, (uint32_t)region.size.height, (uint32_t)(is3D ? region.size.depth : 1)};
	VkImage image = _img->image;
	VkBuffer sb = st.buf;
	bool ok = vk->immediate([&](VkCommandBuffer cb) {
		if (up)
			vk->vkCmdCopyBufferToImage(cb, sb, image, VK_IMAGE_LAYOUT_GENERAL, 1, &c);
		else
			vk->vkCmdCopyImageToBuffer(cb, image, VK_IMAGE_LAYOUT_GENERAL, sb, 1, &c);
		VkMemoryBarrier mb{VK_STRUCTURE_TYPE_MEMORY_BARRIER, nullptr, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_HOST_READ_BIT | VK_ACCESS_MEMORY_READ_BIT};
		vk->vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT | VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0, 1, &mb, 0,
		                         nullptr, 0, nullptr);
	});
	if (ok && !up)
		for (NSUInteger z = 0; z < region.size.depth; z++)
			for (NSUInteger y = 0; y < region.size.height; y++)
				memcpy((uint8_t *)bytes + z * bpi + y * bpr, (const uint8_t *)st.map + (z * region.size.height + y) * rowBytes, rowBytes);
	vk->free(st);
	return ok;
}

- (void)replaceRegion:(MTLRegion)region mipmapLevel:(NSUInteger)level slice:(NSUInteger)slice withBytes:(const void *)bytes
          bytesPerRow:(NSUInteger)bpr bytesPerImage:(NSUInteger)bpi
{
	if (gTraceRes) anaTraceRes("replaceRegion %s (%ld,%ld %lux%lu) bpr %lu", anaTexDesc(self), (long)region.origin.x, (long)region.origin.y,
	                           (unsigned long)region.size.width, (unsigned long)region.size.height, (unsigned long)bpr);
	[self copyRegion:region level:level slice:slice bytes:(void *)bytes bytesPerRow:bpr bytesPerImage:bpi toImage:YES];
}
- (void)replaceRegion:(MTLRegion)region mipmapLevel:(NSUInteger)level withBytes:(const void *)bytes bytesPerRow:(NSUInteger)bpr
{
	if (gTraceRes) anaTraceRes("replaceRegion %s (%ld,%ld %lux%lu) bpr %lu", anaTexDesc(self), (long)region.origin.x, (long)region.origin.y,
	                           (unsigned long)region.size.width, (unsigned long)region.size.height, (unsigned long)bpr);
	[self copyRegion:region level:level slice:0 bytes:(void *)bytes bytesPerRow:bpr bytesPerImage:0 toImage:YES];
}
- (void)getBytes:(void *)bytes bytesPerRow:(NSUInteger)bpr bytesPerImage:(NSUInteger)bpi fromRegion:(MTLRegion)region
     mipmapLevel:(NSUInteger)level slice:(NSUInteger)slice
{
	if (gTraceRes) anaTraceRes("getBytes %s (%ld,%ld %lux%lu) bpr %lu", anaTexDesc(self), (long)region.origin.x, (long)region.origin.y,
	                           (unsigned long)region.size.width, (unsigned long)region.size.height, (unsigned long)bpr);
	[self copyRegion:region level:level slice:slice bytes:bytes bytesPerRow:bpr bytesPerImage:bpi toImage:NO];
}
- (void)getBytes:(void *)bytes bytesPerRow:(NSUInteger)bpr fromRegion:(MTLRegion)region mipmapLevel:(NSUInteger)level
{
	if (gTraceRes) anaTraceRes("getBytes %s (%ld,%ld %lux%lu) bpr %lu", anaTexDesc(self), (long)region.origin.x, (long)region.origin.y,
	                           (unsigned long)region.size.width, (unsigned long)region.size.height, (unsigned long)bpr);
	[self copyRegion:region level:level slice:0 bytes:bytes bytesPerRow:bpr bytesPerImage:0 toImage:NO];
}

// ---- IOSurface contents (R4.11.3) ----
- (BOOL)hasSurface { return _img->surface != nullptr || _linearBuf != nil; }
// The texture's backing data was changed by the CPU behind Metal's back (a client drew into the IOSurface, then said
// so): what the GPU holds is stale, so the next command buffer that uses the texture uploads the surface again,
// whatever its seed says. Textures without a surface keep their contents on the GPU only (replaceRegion writes there
// at once), and a texture over a buffer is copied from it at every use, so for them there is nothing to do.
- (void)didModifyData
{
	if (!_img || !_img->surface) return;
	std::lock_guard<std::mutex> g(_img->surfaceLock);
	_img->lastSeed = UINT32_MAX;
	if (gTraceRes) anaTraceRes("didModifyData %s", anaTexDesc(self));
}
- (void)setLinearBuffer:(AnaBuffer *)b offset:(NSUInteger)off bytesPerRow:(NSUInteger)bpr
{
	_linearBuf = b;
	_linearOff = off;
	_linearBpr = bpr;
}

// before a command buffer uses the texture: the surface's CPU contents into the image if they changed
- (VkBufferImageCopy)linearCopy
{
	VkBufferImageCopy c{};
	c.bufferOffset = _linearOff;
	c.bufferRowLength = (uint32_t)(_linearBpr / _fmt->bytes * _fmt->blockW);
	c.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, (uint32_t)_baseLevel, (uint32_t)_baseLayer, 1};
	c.imageExtent = {(uint32_t)_width, (uint32_t)_height, 1};
	return c;
}

- (void)uploadSurfaceIn:(VkCommandBuffer)cb staging:(uint8_t *(^)(size_t, VkBuffer *, uint64_t *))upload
{
	AnaImage *im = _img.get();
	if (_linearBuf) { // the buffer's bytes may have changed by CPU or GPU: copy them every time (GPU to GPU)
		VkBufferImageCopy c = [self linearCopy];
		self.anaDevice.vk->vkCmdCopyBufferToImage(cb, _linearBuf.mem->a.buf, im->image, VK_IMAGE_LAYOUT_GENERAL, 1, &c);
		return;
	}
	if (!im->surface)
		return;
	std::lock_guard<std::mutex> g(im->surfaceLock);
	uint32_t seed = IOSurfaceGetSeed(im->surface);
	if (seed == im->lastSeed)
		return;
	if (im->twinSet) { // the processor wrote into pages that are not the picture any more: its change is all we have
		anaTwinClear(IOSurfaceGetID(im->surface));
		im->twinSet = false;
		im->noTwin = true;
		anaLog("surface %u: written by the processor while shown from video memory", IOSurfaceGetID(im->surface));
	}
	VkBufferImageCopy pc;
	if (surfacePages(im, &pc)) {
		self.anaDevice.vk->vkCmdCopyBufferToImage(cb, im->pages.buf, im->image, VK_IMAGE_LAYOUT_GENERAL, 1, &pc);
		im->lastSeed = seed;
		return;
	}
	IOSurfaceLock(im->surface, kIOSurfaceLockReadOnly, nullptr);
	const uint8_t *base = (const uint8_t *)IOSurfaceGetBaseAddressOfPlane(im->surface, im->plane);
	size_t pitch = IOSurfaceGetBytesPerRowOfPlane(im->surface, im->plane);
	uint32_t w = im->extent.width, h = im->extent.height;
	size_t row = (size_t)w * im->fmt->bytes;
	if (!base) { // protected surfaces read as NULL (R4.11.4): nothing to upload
		IOSurfaceUnlock(im->surface, kIOSurfaceLockReadOnly, nullptr);
		im->lastSeed = seed;
		return;
	}
	// straight from the surface into the command buffer's upload memory (one CPU copy)
	VkBuffer vb;
	uint64_t off;
	uint8_t *dst = upload(row * h, &vb, &off);
	if (!dst) {
		IOSurfaceUnlock(im->surface, kIOSurfaceLockReadOnly, nullptr);
		return;
	}
	if (pitch == row)
		memcpy(dst, base, row * h);
	else
		for (uint32_t y = 0; y < h; y++)
			memcpy(dst + y * row, base + y * pitch, row);
	IOSurfaceUnlock(im->surface, kIOSurfaceLockReadOnly, nullptr);
	AnaVk *vk = self.anaDevice.vk;
	VkBufferImageCopy c{};
	c.bufferOffset = off;
	c.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
	c.imageExtent = {w, h, 1};
	vk->vkCmdCopyBufferToImage(cb, vb, im->image, VK_IMAGE_LAYOUT_GENERAL, 1, &c);
	im->lastSeed = seed;
}

// after a command buffer wrote the texture: the image into the readback buffer (recorded in cb); returns the block
// that copies it into the surface when the command buffer has completed
- (dispatch_block_t)readbackSurfaceIn:(VkCommandBuffer)cb
{
	std::shared_ptr<AnaImage> keep = _img;
	AnaImage *im = keep.get();
	if (_linearBuf) { // back into the buffer's bytes, on the GPU
		VkBufferImageCopy c = [self linearCopy];
		self.anaDevice.vk->vkCmdCopyImageToBuffer(cb, im->image, VK_IMAGE_LAYOUT_GENERAL, _linearBuf.mem->a.buf, 1, &c);
		return nil;
	}
	if (!im->surface)
		return nil;
	AnaVk *vk = self.anaDevice.vk;
	uint32_t w = im->extent.width, h = im->extent.height;
	size_t row = (size_t)w * im->fmt->bytes;
	// A surface the display shows: its picture goes into its twin, card to card. The first time also into the pages, and
	// the display is told when that command buffer is done; from then on the twin alone.
	bool tellTwin = false;
	const uint32_t sid = IOSurfaceGetID(im->surface);
	if (im->plane == 0 && im->fmt->bytes == 4 && w >= 640 && h >= 480 && IOSurfaceGetPixelFormat(im->surface) == 'BGRA' && anaTwinUsable()) {
		uint32_t state = anaTwinState(sid);
		std::lock_guard<std::mutex> g(im->surfaceLock);
		if (im->twinSet && !(state & kTwinSet)) im->twinSet = false, im->twinLost = true; // the driver gave it up: the pages again
		if (!im->noTwin && state && (im->twin.buf || vk->alloc(row * h, anaTwinMapped(), im->twin))) {
			VkBufferImageCopy t{};
			t.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
			t.imageExtent = {w, h, 1};
			vk->vkCmdCopyImageToBuffer(cb, im->image, VK_IMAGE_LAYOUT_GENERAL, im->twin.buf, 1, &t);
			if (im->twinSet)
				return nil;
			tellTwin = true;
		}
	}
	VkBufferImageCopy pc;
	bool inPlace;
	{
		std::lock_guard<std::mutex> g(im->surfaceLock);
		inPlace = surfacePages(im, &pc);
	}
	if (inPlace && !tellTwin && !im->twinLost) {
		vk->vkCmdCopyImageToBuffer(cb, im->image, VK_IMAGE_LAYOUT_GENERAL, im->pages.buf, 1, &pc);
		return ^{ // nothing left to copy, but the others must see a new seed
			std::lock_guard<std::mutex> g(keep->surfaceLock);
			IOSurfaceLock(keep->surface, 0, nullptr);
			IOSurfaceUnlock(keep->surface, 0, nullptr);
			keep->lastSeed = IOSurfaceGetSeed(keep->surface);
		};
	}
	{
		std::lock_guard<std::mutex> g(im->surfaceLock);
		if (!im->readback.buf && !vk->alloc(row * h, true, im->readback)) {
			anaLog("IOSurface texture: no readback memory");
			return nil;
		}
	}
	VkBufferImageCopy c{};
	c.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
	c.imageExtent = {w, h, 1};
	vk->vkCmdCopyImageToBuffer(cb, im->image, VK_IMAGE_LAYOUT_GENERAL, im->readback.buf, 1, &c);
	return ^{
		if (tellTwin) {
			bool first = false;
			{
				std::lock_guard<std::mutex> g(keep->surfaceLock);
				if (!keep->twinSet && !keep->noTwin && (anaTwinSet(sid, anaTwinMapped() ? (uint64_t)keep->twin.map : keep->twin.addr, row * h, (uint32_t)row) & kTwinSet))
					keep->twinSet = first = true;
			}
			if (first) {
				anaLog("surface %u: shown from video memory from now on", sid);
				keepTwinned(keep);
			}
		}
		std::lock_guard<std::mutex> g(keep->surfaceLock);
		uint64_t t0 = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
		IOSurfaceLock(keep->surface, 0, nullptr);
		uint64_t t1 = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
		uint8_t *base = (uint8_t *)IOSurfaceGetBaseAddressOfPlane(keep->surface, keep->plane);
		size_t pitch = IOSurfaceGetBytesPerRowOfPlane(keep->surface, keep->plane);
		if (base)
			for (uint32_t y = 0; y < h; y++)
				memcpy(base + y * pitch, (const uint8_t *)keep->readback.map + y * row, row);
		uint64_t t2 = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
		IOSurfaceUnlock(keep->surface, 0, nullptr);
		uint64_t t3 = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
		keep->lastSeed = IOSurfaceGetSeed(keep->surface); // our own write: no upload next time
		if (keep->twinLost && base) {
			if (!keep->twinSet) anaTwinClear(sid);
			keep->twinLost = false;
			anaLog("surface %u: the driver gave its twin up, shown from its pages again", sid);
		}
		// debug (plist DisplayTrace = 1): each write-back of a display-sized surface, how much of it is not black: a grid
		// over the frame, and a row through the Dock; to find the frame a flash comes from
		static const bool trace = [] {
			NSDictionary *pl = [NSDictionary dictionaryWithContentsOfFile:@"/Library/Preferences/net.summyt.anathema.metal.plist"];
			return [pl[@"DisplayTrace"] isKindOfClass:[NSNumber class]] && [pl[@"DisplayTrace"] boolValue];
		}();
		if (trace && base && w >= 1024 && h >= 600) {
			int lit = 0, dock = 0;
			auto on = [&](uint32_t x, uint32_t y) {
				const uint8_t *px = base + y * pitch + x * 4;
				return (px[0] | px[1] | px[2]) != 0;
			};
			for (int i = 0; i < 64; i++) {
				lit += on((uint32_t)((i % 8) * w / 8 + w / 16), (uint32_t)((i / 8) * h / 8 + h / 16));
				dock += on((uint32_t)(i * w / 64 + w / 128), h * 955 / 1000);
			}
			anaLog("display surface %u written back: %d of 64 lit, dock row %d of 64", IOSurfaceGetID(keep->surface), lit, dock);
		}
		static std::atomic<int> n{0};
		if ((++n & 63) == 1)
			anaLog("IOSurface write-back %ux%u: lock %.2f ms, copy %.2f ms, unlock %.2f ms", w, h, (t1 - t0) / 1e6, (t2 - t1) / 1e6, (t3 - t2) / 1e6);
	};
}

@end

// ---- texture buffers ----
@implementation AnaBufferTexture {
	AnaBuffer *_buffer;
	NSUInteger _offset, _bpr, _w;
	MTLPixelFormat _fmtB;
	const AnaFormat *_fB;
	MTLTextureUsage _u;
	MTLResourceOptions _opt;
	VkBufferView _view;
	uint32_t _uSlot, _sSlot;
}
- (instancetype)initWithDevice:(AnaDevice *)d buffer:(AnaBuffer *)b offset:(NSUInteger)off bytesPerRow:(NSUInteger)bpr
                    descriptor:(MTLTextureDescriptor *)desc
{
	if (!(self = [super initWithDevice:d]))
		return nil;
	AnaVk *vk = d.vk;
	_fB = anaFormat(desc.pixelFormat);
	if (!b || !_fB || _fB->blockW != 1 || _fB->depth || _fB->stencil || !vk->maxTexel) {
		anaLog("texture buffer: format %lu or texel buffers unsupported", (unsigned long)desc.pixelFormat);
		return nil;
	}
	_buffer = b;
	_offset = off;
	_bpr = bpr;
	_w = desc.width;
	_fmtB = desc.pixelFormat;
	_u = desc.usage;
	_opt = desc.resourceOptions;
	uint64_t range = (uint64_t)_w * _fB->bytes;
	if (off + range > b.length || off % 16) { // Metal's minimum texture buffer alignment here is 16 or more
		anaLog("texture buffer: %lu texels at offset %lu do not fit a %lu-byte buffer", (unsigned long)_w, (unsigned long)off, (unsigned long)b.length);
		return nil;
	}
	VkFormatProperties fp{};
	vk->vkGetPhysicalDeviceFormatProperties(vk->phys, _fB->vk, &fp);
	bool canRead = fp.bufferFeatures & VK_FORMAT_FEATURE_UNIFORM_TEXEL_BUFFER_BIT;
	bool canWrite = fp.bufferFeatures & VK_FORMAT_FEATURE_STORAGE_TEXEL_BUFFER_BIT;
	if (!canRead && !canWrite) {
		anaLog("texture buffer: %s has no texel buffers of format %lu (03 §10.9 conversion path not done)", vk->props.deviceName,
		       (unsigned long)desc.pixelFormat);
		return nil;
	}
	VkBufferViewCreateInfo bvi{VK_STRUCTURE_TYPE_BUFFER_VIEW_CREATE_INFO};
	bvi.buffer = b.mem->a.buf;
	bvi.format = _fB->vk;
	bvi.offset = off;
	bvi.range = range;
	if (vk->vkCreateBufferView(vk->dev, &bvi, nullptr, &_view) != VK_SUCCESS)
		return nil;
	if (canRead) {
		_uSlot = vk->takeSlot(3);
		vk->writeTexelSlot(3, _uSlot, _view);
	}
	if (canWrite && (_u & MTLTextureUsageShaderWrite)) {
		_sSlot = vk->takeSlot(4);
		vk->writeTexelSlot(4, _sSlot, _view);
	}
	return self;
}
- (void)dealloc
{
	AnaVk *vk = AnaVk::get();
	if (_uSlot && _uSlot != UINT32_MAX) vk->giveSlot(3, _uSlot);
	if (_sSlot && _sSlot != UINT32_MAX) vk->giveSlot(4, _sSlot);
	if (_view) vk->vkDestroyBufferView(vk->dev, _view, nullptr);
}
- (uint32_t)sampledSlot { return _uSlot == UINT32_MAX ? 0 : _uSlot; }
- (uint32_t)storageSlot { return _sSlot == UINT32_MAX ? 0 : _sSlot; }
- (BOOL)hasSurface { return NO; }
- (MTLTextureType)textureType { return MTLTextureTypeTextureBuffer; }
- (MTLPixelFormat)pixelFormat { return _fmtB; }
- (const AnaFormat *)format { return _fB; }
- (NSUInteger)width { return _w; }
- (NSUInteger)height { return 1; }
- (NSUInteger)depth { return 1; }
- (NSUInteger)mipmapLevelCount { return 1; }
- (NSUInteger)arrayLength { return 1; }
- (NSUInteger)sampleCount { return 1; }
- (MTLTextureUsage)usage { return _u; }
- (id<MTLBuffer>)buffer { return _buffer; }
- (NSUInteger)bufferOffset { return _offset; }
- (NSUInteger)bufferBytesPerRow { return _bpr; }
- (MTLResourceOptions)resourceOptions { return _opt; }
- (NSUInteger)allocatedSize { return _w * _fB->bytes; }
- (MTLResourceID)gpuResourceID { MTLResourceID r; r._impl = ((uint64_t)self.storageSlot << 32) | self.sampledSlot; return r; }
// CPU access goes straight to the buffer's bytes
- (void)replaceRegion:(MTLRegion)region mipmapLevel:(NSUInteger)level withBytes:(const void *)bytes bytesPerRow:(NSUInteger)bpr
{
	if (region.origin.x + region.size.width <= _w && _buffer.contents)
		memcpy((uint8_t *)_buffer.contents + _offset + region.origin.x * _fB->bytes, bytes, region.size.width * _fB->bytes);
}
- (void)getBytes:(void *)bytes bytesPerRow:(NSUInteger)bpr fromRegion:(MTLRegion)region mipmapLevel:(NSUInteger)level
{
	if (region.origin.x + region.size.width <= _w && _buffer.contents)
		memcpy(bytes, (const uint8_t *)_buffer.contents + _offset + region.origin.x * _fB->bytes, region.size.width * _fB->bytes);
}
@end
