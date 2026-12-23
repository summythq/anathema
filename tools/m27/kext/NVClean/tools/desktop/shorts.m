// shorts [SECONDS]: very many very short jobs for the card, 32 at a time, through Metal. Each writes 256 bytes; now and then they are looked at. It says how
// many a second were finished. What the driver makes of their interrupts is in its property NVCleanInterrupt (src/kext/irqguard.h). MIT licence.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <stdatomic.h>
#include <time.h>
static double now(void) { return clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / 1e9; }
int main(int argc, char **argv)
{
	setvbuf(stdout, NULL, _IOLBF, 0);
	@autoreleasepool {
		const double secs = argc > 1 ? atof(argv[1]) : 5;
		id<MTLDevice> d = MTLCreateSystemDefaultDevice();
		if (!d) { printf("shorts: no Metal device\n"); return 2; }
		id<MTLCommandQueue> q = [d newCommandQueueWithMaxCommandBufferCount:64];
		id<MTLBuffer> b = [d newBufferWithLength:32 * 256 options:MTLResourceStorageModeShared];
		dispatch_semaphore_t room = dispatch_semaphore_create(0); for (int i = 0; i < 32; i++) dispatch_semaphore_signal(room); // created with 32 it must not be freed below 32
		static _Atomic long done, failed; long n = 0, wrong = 0; const double t0 = now(); double slowest = 0, last = t0;
		for (double t = t0; t - t0 < secs; t = now()) @autoreleasepool {
			if (dispatch_semaphore_wait(room, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC))) { printf("shorts: a job did not end in 5 s, after %ld\n", n); return 1; }
			const double u = now(); if (u - last > slowest) slowest = u - last; last = u;
			id<MTLCommandBuffer> c = [q commandBuffer]; id<MTLBlitCommandEncoder> e = [c blitCommandEncoder];
			[e fillBuffer:b range:NSMakeRange((n % 32) * 256, 256) value:(uint8_t)(n / 32)]; [e endEncoding];
			[c addCompletedHandler:^(id<MTLCommandBuffer> x) { if (x.status == MTLCommandBufferStatusCompleted) atomic_fetch_add(&done, 1); else atomic_fetch_add(&failed, 1); dispatch_semaphore_signal(room); }];
			[c commit]; n++;
			if (n % 4096 == 0) { [c waitUntilCompleted]; const uint8_t *p = b.contents; for (int i = 0; i < 32 * 256; i++) wrong += p[i] != (uint8_t)(n / 32 - 1); }
		}
		for (int i = 0; i < 32; i++) if (dispatch_semaphore_wait(room, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC))) { printf("shorts: a job did not end in 5 s, at the end\n"); return 1; }
		const double t = now() - t0;
		printf("shorts: %.0f jobs a second (%ld in %.1f s), %ld failed, %ld bytes wrong, longest wait %.1f ms\n", done / t, (long)done, t, (long)failed, wrong, slowest * 1e3);
		return failed || wrong ? 1 : 0;
	}
}
