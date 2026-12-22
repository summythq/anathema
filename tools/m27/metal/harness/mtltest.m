// SPDX-License-Identifier: MIT
// mtltest: runs test cases (manifest.h) through the public Metal API on the system default device: compiles the MSL
// with newLibraryWithSource:, makes the buffers, dispatches, compares. The same cases run through vkrun as SPIR-V.
//   mtltest [-n ITERATIONS] CASEDIR/case.mf...      prints PASS/FAIL per case; exit status = failures
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <mach/mach_time.h>
#include "manifest.h"

static double now(void)
{
	static mach_timebase_info_data_t tb;
	if (!tb.denom) mach_timebase_info(&tb);
	return (double)mach_absolute_time() * tb.numer / tb.denom / 1e9;
}

static void encodeCase(id<MTLComputeCommandEncoder> enc, struct manifest *m, __strong id<MTLBuffer> *bufs,
                       id<MTLComputePipelineState> pso, MTLSize grid, MTLSize tg)
{
	[enc setComputePipelineState:pso];
	for (int i = 0; i < m->nbuf; i++) {
		if (m->buf[i].mode & MF_BYTES) [enc setBytes:m->buf[i].data length:m->buf[i].size atIndex:m->buf[i].slot];
		else [enc setBuffer:bufs[i] offset:0 atIndex:m->buf[i].slot];
	}
	for (int s = 0; s < 31; s++)
		if (m->tgmem[s]) [enc setThreadgroupMemoryLength:m->tgmem[s] atIndex:s];
	if (m->threads) [enc dispatchThreads:grid threadsPerThreadgroup:tg];
	else [enc dispatchThreadgroups:grid threadsPerThreadgroup:tg];
}

static int runCase(id<MTLDevice> dev, id<MTLCommandQueue> q, const char *path, int iters)
{
	struct manifest m;
	if (mf_load(&m, path)) return 1;
	char mslPath[1100];
	snprintf(mslPath, sizeof mslPath, "%s/%s", m.dir, m.msl);
	NSError *e = nil;
	NSString *src = [NSString stringWithContentsOfFile:@(mslPath) encoding:NSUTF8StringEncoding error:&e];
	MTLCompileOptions *co = [MTLCompileOptions new];
	co.mathMode = MTLMathModeSafe;
	double t0 = now();
	id<MTLLibrary> lib = src ? [dev newLibraryWithSource:src options:co error:&e] : nil;
	double tLib = now() - t0;
	if (!lib) { printf("FAIL %s: library: %s\n", m.kernel, e.description.UTF8String); return 1; }
	id<MTLFunction> fn = [lib newFunctionWithName:@(m.kernel)];
	t0 = now();
	id<MTLComputePipelineState> pso = fn ? [dev newComputePipelineStateWithFunction:fn error:&e] : nil;
	double tPso = now() - t0;
	if (!pso) { printf("FAIL %s: pipeline: %s\n", m.kernel, e.description.UTF8String); return 1; }
	id<MTLBuffer> bufs[40] = {nil};
	for (int i = 0; i < m.nbuf; i++)
		if (!(m.buf[i].mode & MF_BYTES))
			bufs[i] = [dev newBufferWithBytes:m.buf[i].data length:m.buf[i].size options:MTLResourceStorageModeShared];
	for (int k = 0; k < m.nptr; k++) { // pointers in memory: gpuAddress values
		id<MTLBuffer> d = nil, sb = nil;
		for (int i = 0; i < m.nbuf; i++) {
			if (m.buf[i].slot == m.ptrs[k].dst && bufs[i]) d = bufs[i];
			if (m.buf[i].slot == m.ptrs[k].src && bufs[i]) sb = bufs[i];
		}
		uint64_t a64 = sb.gpuAddress + m.ptrs[k].srcoff;
		memcpy((uint8_t *)d.contents + m.ptrs[k].dstoff, &a64, 8);
	}
	MTLSize grid = MTLSizeMake(m.grid[0], m.grid[1], m.grid[2]), tg = MTLSizeMake(m.tg[0], m.tg[1], m.tg[2]);
	id<MTLCommandBuffer> cb = [q commandBuffer];
	id<MTLComputeCommandEncoder> enc = [cb computeCommandEncoder];
	encodeCase(enc, &m, bufs, pso, grid, tg);
	[enc endEncoding];
	[cb commit];
	[cb waitUntilCompleted];
	if (cb.status != MTLCommandBufferStatusCompleted) {
		printf("FAIL %s: command buffer status %ld %s\n", m.kernel, (long)cb.status, cb.error.description.UTF8String ?: "");
		return 1;
	}
	long bad = 0;
	for (int i = 0; i < m.nbuf; i++)
		if (m.buf[i].mode & MF_OUT) bad += mf_compare(&m.buf[i], bufs[i].contents, m.kernel);
	printf("%s %s on %s (library %.1f ms, pipeline %.1f ms)\n", bad ? "FAIL" : "PASS", m.kernel, dev.name.UTF8String, tLib * 1e3, tPso * 1e3);
	if (iters > 0) {
		// steady state: N dispatches in one command buffer (a Serial encoder: a barrier after each)
		cb = [q commandBuffer];
		enc = [cb computeCommandEncoder];
		for (int r = 0; r < iters; r++) encodeCase(enc, &m, bufs, pso, grid, tg);
		[enc endEncoding];
		t0 = now();
		[cb commit];
		[cb waitUntilCompleted];
		double t = now() - t0;
		printf("time %s: %.3f us per dispatch (%d dispatches)\n", m.kernel, t / iters * 1e6, iters);
	}
	return bad ? 1 : 0;
}

int main(int argc, char **argv)
{
	@autoreleasepool {
		int iters = 0, ai = 1, fails = 0;
		if (argc > 2 && !strcmp(argv[1], "-n")) { iters = atoi(argv[2]); ai = 3; }
		id<MTLDevice> dev = MTLCreateSystemDefaultDevice();
		if (!dev) { printf("FAIL: no Metal device (is ANATHEMA_METAL=1 set and the accelerator published?)\n"); return 100; }
		id<MTLCommandQueue> q = [dev newCommandQueue];
		for (int i = ai; i < argc; i++)
			fails += runCase(dev, q, argv[i], iters);
		printf("%d of %d cases failed\n", fails, argc - ai);
		return fails;
	}
}
