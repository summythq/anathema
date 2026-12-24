// SPDX-License-Identifier: MIT
// buffer.mm: MTLBuffer on a Vulkan buffer with a device address (spec 04 §4.3).
#import "runtime.h"
#import "texture.h"
#include <atomic>
#include "calltimes.h"

bool gRecycle = [] {
	NSDictionary *pl = [NSDictionary dictionaryWithContentsOfFile:@"/Library/Preferences/net.summyt.anathema.metal.plist"];
	bool on = !([pl[@"Recycle"] isKindOfClass:[NSNumber class]] && ![pl[@"Recycle"] boolValue]);
	if (!on) anaLog("recycling off (plist Recycle): buffers over client memory and their linear textures are made new every time");
	return on;
}();

// client memory from this size on is used in place (AnaVk::importHost), below that a copy costs less than the mapping
static constexpr NSUInteger kInPlaceMin = 256 << 10;

@implementation AnaBuffer {
	AnaMemRef _mem;
	NSUInteger _length;
	MTLResourceOptions _options;
	MTLPurgeableState _purgeable;
	void *_client;
	BOOL _inPlace; // the client's pages are the buffer
	void (^_dealloc)(void *, NSUInteger);
	std::atomic<bool> _needsZero;
}

- (instancetype)initWithDevice:(AnaDevice *)d length:(NSUInteger)len options:(MTLResourceOptions)opt bytes:(const void *)bytes
                         noCopy:(void *)noCopy deallocator:(void (^)(void *, NSUInteger))dealloc
{
	if (!(self = [super initWithDevice:d]))
		return nil;
	_length = len;
	// unknown option bits are kept and ignored (R4.3.2); Default tracking resolves to Tracked (R4.3.3)
	_options = opt;
	if (((opt & MTLResourceHazardTrackingModeMask) >> MTLResourceHazardTrackingModeShift) == MTLHazardTrackingModeDefault)
		_options |= MTLResourceHazardTrackingModeTracked;
	MTLStorageMode sm = (MTLStorageMode)((opt & MTLResourceStorageModeMask) >> MTLResourceStorageModeShift);
	if (sm == MTLStorageModeMemoryless) {
		anaLog("newBuffer with memoryless storage");
		return nil;
	}
	// Shared and Managed (deprecated: same as Shared, spec 01 §1.0) are host-visible; Private is device-local
	bool host = sm != MTLStorageModePrivate || noCopy;
	AnaAlloc a;
	uint64_t at = 0;
	if (noCopy && len >= kInPlaceMin && !((uint64_t)noCopy & 4095) && d.vk->importHost(noCopy, len, a, &at)) {
		_mem = std::make_shared<AnaMem>(a);
		_client = noCopy;
		_dealloc = dealloc;
		_inPlace = YES;
		return self;
	}
	std::string why;
	const bool rec = noCopy && gRecycle;
	if (rec ? !d.vk->takeRecycled(len, a) : !d.vk->alloc(len, host, a, &why)) {
		anaLog("newBuffer(%lu): %s", (unsigned long)len, rec ? "out of memory" : why.c_str());
		return nil;
	}
	_mem = std::make_shared<AnaMem>(a);
	_mem->recycled = rec;
	if (noCopy) {
		// no host-memory import on Venus (R4.3.10): the client's pages are copied in at each commit that uses
		// the buffer and back when the command buffer completes
		_client = noCopy;
		_dealloc = dealloc;
		ANA_STEP("noCopy buffer: first copy in");
		memcpy(a.map, noCopy, len);
	} else if (host) {
		if (bytes)
			memcpy(a.map, bytes, len);
		else
			memset(a.map, 0, len); // new buffers read as zero (R4.3.6)
	} else {
		VkBuffer vb = a.buf;
		AnaVk *vk = d.vk;
		// zeroed by the first command buffer that uses it (R4.3.6; a fill and a wait here cost a host round trip per
		// buffer on Venus); with initial bytes the copy below covers it all
		_needsZero = !bytes;
		if (bytes) { // Private with initial bytes: no CPU pointer, so through a staging buffer
			AnaAlloc st;
			if (vk->alloc(len, true, st)) {
				memcpy(st.map, bytes, len);
				vk->immediate([&](VkCommandBuffer cb) {
					VkBufferCopy c{0, 0, len};
					vk->vkCmdCopyBuffer(cb, st.buf, vb, 1, &c);
				});
				vk->free(st);
			}
		}
	}
	return self;
}

- (void)dealloc
{
	if (_dealloc)
		_dealloc(_client, _length);
}

- (AnaMemRef)mem { return _mem; }
- (void *)clientBytes { return _inPlace ? nullptr : _client; }
- (NSUInteger)length { return _length; }
- (void *)contents { return _client ? _client : _mem->a.map; }
- (BOOL)takeNeedsZero { return _needsZero.exchange(false); }
// uses the encoders do not see (argument buffers, textures over the buffer): zeroed now
- (void)zeroNow
{
	if (![self takeNeedsZero]) return;
	AnaVk *vk = self.anaDevice.vk;
	VkBuffer vb = _mem->a.buf;
	vk->immediate([&](VkCommandBuffer cb) { vk->vkCmdFillBuffer(cb, vb, 0, VK_WHOLE_SIZE, 0); });
}
- (uint64_t)gpuAddress
{
	if (_needsZero) [self zeroNow];
	return _mem->a.addr;
}
- (MTLResourceOptions)resourceOptions { return _options; }
- (MTLStorageMode)storageMode { return (MTLStorageMode)((_options & MTLResourceStorageModeMask) >> MTLResourceStorageModeShift); }
- (MTLCPUCacheMode)cpuCacheMode { return (MTLCPUCacheMode)(_options & MTLResourceCPUCacheModeMask); }
- (MTLHazardTrackingMode)hazardTrackingMode
{
	return (MTLHazardTrackingMode)((_options & MTLResourceHazardTrackingModeMask) >> MTLResourceHazardTrackingModeShift);
}
- (NSUInteger)allocatedSize { return (_length + 15) & ~(NSUInteger)15; }
- (id<MTLHeap>)heap { return nil; }
- (NSUInteger)heapOffset { return 0; }
- (BOOL)isAliasable { return NO; }
- (void)makeAliasable {}
- (MTLPurgeableState)setPurgeableState:(MTLPurgeableState)state
{
	MTLPurgeableState old = _purgeable ? _purgeable : MTLPurgeableStateNonVolatile;
	if (state != MTLPurgeableStateKeepCurrent)
		_purgeable = state == MTLPurgeableStateEmpty ? MTLPurgeableStateVolatile : state; // never purged (R4.3.13)
	return old;
}
- (void)didModifyRange:(NSRange)range {} // unified memory: CPU writes are already visible (R4.3.11)
- (void)addDebugMarker:(NSString *)marker range:(NSRange)range {}
- (void)removeAllDebugMarkers {}
- (id<MTLTexture>)newTextureWithDescriptor:(MTLTextureDescriptor *)d offset:(NSUInteger)o bytesPerRow:(NSUInteger)b
{
	[self zeroNow];
	if (d.textureType == MTLTextureTypeTextureBuffer)
		return [[AnaBufferTexture alloc] initWithDevice:self.anaDevice buffer:self offset:o bytesPerRow:b descriptor:d];
	const AnaFormat *f = anaFormat(d.pixelFormat);
	if (d.textureType != MTLTextureType2D || !f || f->depth || f->stencil || d.mipmapLevelCount != 1 || !b || b % f->bytes ||
	    o + b * (d.height - 1) + d.width * f->bytes > self.length) {
		anaLog("linear texture over a buffer: unsupported layout (type %lu format %lu bpr %lu)", (unsigned long)d.textureType,
		       (unsigned long)d.pixelFormat, (unsigned long)b);
		return nil;
	}
	AnaTexture *t = [[AnaTexture alloc] initLinearWithDevice:self.anaDevice descriptor:d];
	[t setLinearBuffer:self offset:o bytesPerRow:b];
	return t;
}
- (id<MTLTexture>)newLinearTextureWithDescriptor:(MTLTextureDescriptor *)d offset:(NSUInteger)o bytesPerRow:(NSUInteger)b
                                   bytesPerImage:(NSUInteger)bpi
{
	return [self newTextureWithDescriptor:d offset:o bytesPerRow:b];
}
- (id<MTLBuffer>)newRemoteBufferViewForDevice:(id<MTLDevice>)d { return nil; }
- (id<MTLBuffer>)remoteStorageBuffer { return nil; }
@end
