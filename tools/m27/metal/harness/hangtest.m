// SPDX-License-Identifier: MIT
// hangtest: a program that misbehaves on the GPU, to see that the desktop and the program's next work survive it.
//   hangtest fault|loop [TIMES]     fault: reads an unmapped address; loop: a kernel that never ends
// NOT part of a normal test run: each hang holds the whole GPU up for seconds
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>
int main(int argc, char **argv)
{
	@autoreleasepool {
		id<MTLDevice> dev = MTLCreateSystemDefaultDevice();
		NSError *e = nil;
		id<MTLLibrary> lib = [dev newLibraryWithSource:@"#include <metal_stdlib>\nusing namespace metal; struct S { device uint *p; };\n"
		    "kernel void fault(constant S &s [[buffer(0)]], device uint *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { o[i] = s.p[i * 1024]; }\n"
		    "kernel void loop(device atomic_uint *a [[buffer(1)]], uint i [[thread_position_in_grid]]) { while (atomic_fetch_add_explicit(a, 1u, memory_order_relaxed) != 0xffffffffu) {} }\n"
		    "kernel void good(device uint *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { o[i] = i * 3 + 1; }" options:nil error:&e];
		if (!lib || argc < 2) return printf("%s\n", e ? e.description.UTF8String : "hangtest fault|loop [TIMES]"), 2;
		id<MTLCommandQueue> q = [dev newCommandQueue];
		uint64_t bad = 0x7000dead0000ull;
		id<MTLBuffer> s = [dev newBufferWithBytes:&bad length:8 options:0], o = [dev newBufferWithLength:4096 options:0];
		int times = argc > 2 ? atoi(argv[2]) : 1, right = 0;
		for (int k = 0; k < times * 2; k++) {
			NSString *name = k & 1 ? @"good" : @(argv[1]);
			id<MTLComputePipelineState> p = [dev newComputePipelineStateWithFunction:[lib newFunctionWithName:name] error:&e];
			if (!p) return printf("%s: %s\n", name.UTF8String, e.description.UTF8String), 2;
			memset(o.contents, 0, 4096);
			id<MTLCommandBuffer> cb = [q commandBuffer];
			id<MTLComputeCommandEncoder> en = [cb computeCommandEncoder];
			[en setComputePipelineState:p];
			[en setBuffer:s offset:0 atIndex:0];
			[en setBuffer:o offset:0 atIndex:1];
			[en dispatchThreads:MTLSizeMake(1024, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
			[en endEncoding];
			CFTimeInterval t0 = CACurrentMediaTime();
			[cb commit];
			[cb waitUntilCompleted];
			int ok = 1;
			for (int i = 0; i < 1024; i++) ok &= ((uint32_t *)o.contents)[i] == (uint32_t)i * 3 + 1;
			right += (k & 1) && ok;
			printf("%s: status %ld after %.2f s%s%s\n", name.UTF8String, (long)cb.status, CACurrentMediaTime() - t0, k & 1 ? ok ? ", right" : ", WRONG" : "",
			       cb.error ? [@", " stringByAppendingString:cb.error.localizedDescription].UTF8String : "");
			fflush(stdout);
		}
		printf("good work done after a bad one: %d of %d\n", right, times);
		return 0;
	}
}
