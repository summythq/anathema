// Draws what WindowServer draws for a window shadow, off screen, and reads the pixels back:
//   MPSImageBox on a white square (the blur), and CoreAnimation layers with shadows through CARenderer.
// Prints a row of values across the square's left edge: a working blur falls off smoothly, a broken one steps.
// Run with ANATHEMA_METAL=1. Exit 0 when every case blurred.
#import <AppKit/AppKit.h>
#import <Metal/Metal.h>
#import <MetalPerformanceShaders/MetalPerformanceShaders.h>
#import <QuartzCore/QuartzCore.h>

#define N 512
static id<MTLDevice> dev;
static id<MTLCommandQueue> queue;

static id<MTLTexture> texture(void)
{
	MTLTextureDescriptor *d = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm
	                                                                             width:N height:N mipmapped:NO];
	d.usage = MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite | MTLTextureUsageRenderTarget;
	d.storageMode = MTLStorageModeShared;
	return [dev newTextureWithDescriptor:d];
}

static void finish(id<MTLCommandBuffer> cb)
{
	[cb commit];
	[cb waitUntilCompleted];
	if (cb.status != MTLCommandBufferStatusCompleted)
		printf("  command buffer status %lu: %s\n", (unsigned long)cb.status, cb.error.localizedDescription.UTF8String);
}

// channel c of the middle row, every 8 pixels over 96..224; returns whether it has values strictly between the ends
static BOOL row(const char *name, id<MTLTexture> t, int c)
{
	static uint8_t p[N * N * 4];
	[t getBytes:p bytesPerRow:N * 4 fromRegion:MTLRegionMake2D(0, 0, N, N) mipmapLevel:0];
	printf("%-22s %c:", name, "BGRA"[c]);
	int lo = 255, hi = 0, soft = 0;
	for (int x = 96; x <= 224; x += 8) {
		int v = p[(N / 2 * N + x) * 4 + c];
		lo = v < lo ? v : lo;
		hi = v > hi ? v : hi;
		printf(" %3d", v);
	}
	for (int x = 96; x <= 224; x++) {
		int v = p[(N / 2 * N + x) * 4 + c];
		soft += v > lo + 8 && v < hi - 8;
	}
	printf("  (%d in between)\n", soft);
	return soft >= 6;
}

static BOOL box(void)
{
	id<MTLTexture> src = texture(), dst = texture();
	static uint8_t p[N * N * 4];
	for (int y = 128; y < 384; y++)
		for (int x = 160; x < 352; x++)
			memset(p + (y * N + x) * 4, 255, 4);
	[src replaceRegion:MTLRegionMake2D(0, 0, N, N) mipmapLevel:0 withBytes:p bytesPerRow:N * 4];
	MPSImageBox *blur = [[MPSImageBox alloc] initWithDevice:dev kernelWidth:41 kernelHeight:41];
	id<MTLCommandBuffer> cb = [queue commandBuffer];
	[blur encodeToCommandBuffer:cb sourceTexture:src destinationTexture:dst];
	finish(cb);
	row("square (source)", src, 3);
	return row("MPSImageBox 41", dst, 3);
}

static BOOL layer(const char *name, CGFloat radius, BOOL path)
{
	id<MTLTexture> t = texture();
	CARenderer *r = [CARenderer rendererWithMTLTexture:t options:@{kCARendererMetalCommandQueue: queue}];
	CALayer *root = [CALayer layer], *win = [CALayer layer];
	root.frame = CGRectMake(0, 0, N, N);
	win.frame = CGRectMake(160, 128, 192, 256);
	win.backgroundColor = CGColorGetConstantColor(kCGColorWhite);
	win.shadowColor = CGColorGetConstantColor(kCGColorBlack);
	win.shadowOpacity = 0.5;
	win.shadowRadius = radius;
	win.shadowOffset = CGSizeZero;
	if (path) {
		CGPathRef p = CGPathCreateWithRect(win.bounds, NULL);
		win.shadowPath = p;
		CGPathRelease(p);
	}
	[root addSublayer:win];
	r.layer = root;
	r.bounds = root.frame;
	[CATransaction flush];
	[r beginFrameAtTime:CACurrentMediaTime() timeStamp:NULL];
	[r addUpdateRect:r.bounds];
	[r render];
	[r endFrame];
	finish([queue commandBuffer]);
	// expected: alpha 255 inside, at most 128 just outside, falling to 0
	return row(name, t, 3);
}

int main(void)
{
	@autoreleasepool {
		dev = MTLCreateSystemDefaultDevice();
		if (!dev) {
			puts("no Metal device (ANATHEMA_METAL=1 and anametal?)");
			return 2;
		}
		printf("device %s\n", dev.name.UTF8String);
		fflush(stdout);
		queue = [dev newCommandQueue];
		int bad = !box();
		bad += !layer("CA shadow radius 20", 20, NO);
		bad += !layer("CA shadow with path", 20, YES);
		printf("%d case(s) without a soft edge\n", bad);
		return bad != 0;
	}
}
