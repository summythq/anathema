// SPDX-License-Identifier: MIT
// rttest: the runtime conformance cases of spec 06-tests/04 (RT-1-xx) through the public Metal API, on the system
// default device. Prints one PASS/FAIL line per case with what was observed. RT-1-40, 41 and 43 run child processes
// of this binary (--child...). RT-1-41 uses the layer's test hooks (ANATHEMA_METAL_TEST_LOSE, a command buffer label
// that reports device loss; ANATHEMA_METAL_WATCHDOG_MS) instead of faulting a real GPU. 56 is T-AIR-56 (reflection),
// 57 the memory of a program that runs for long.
//   rttest [CASE-NUMBER...]
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>
#include <stdatomic.h>
#include <crt_externs.h>
#include <mach/mach.h>
#include <mach-o/dyld.h>
#include <signal.h>
#include <spawn.h>
#include <sys/mman.h>
#include <sys/wait.h>

static NSString *const kSource = @"#include <metal_stdlib>\n"
	"using namespace metal;\n"
	"kernel void mul3(device uint *out [[buffer(0)]], uint gid [[thread_position_in_grid]]) { out[gid] = gid * 3; }\n"
	"kernel void mul3_3d(device uint *out [[buffer(0)]], uint3 g [[thread_position_in_grid]], uint3 n [[threads_per_grid]]) {\n"
	"  uint i = (g.z * n.y + g.y) * n.x + g.x; out[i] = i * 3; }\n"
	"kernel void tptg(device uint4 *out [[buffer(0)]], uint2 g [[thread_position_in_grid]], uint2 t [[threads_per_threadgroup]]) {\n"
	"  out[g.y * 1024 + g.x] = uint4(t.x, t.y, g.x, g.y); }\n"
	"kernel void simdw(device uint *out [[buffer(0)]], uint w [[threads_per_simdgroup]], uint gid [[thread_position_in_grid]]) { out[gid] = w; }\n"
	"kernel void write_ind(device uint *ind [[buffer(0)]]) { ind[4] = 17; ind[5] = 3; ind[6] = 1; }\n"
	"kernel void group_ids(device atomic_uint *cnt [[buffer(0)]], device uint2 *ids [[buffer(1)]], uint2 g [[threadgroup_position_in_grid]],\n"
	"  uint l [[thread_index_in_threadgroup]]) { if (l == 0) { uint i = atomic_fetch_add_explicit(cnt, 1u, memory_order_relaxed); ids[i] = g; } }\n"
	"kernel void affine(device const uint *x [[buffer(0)]], device uint *y [[buffer(1)]], constant uint &k [[buffer(2)]], uint gid [[thread_position_in_grid]]) {\n"
	"  y[gid] = x[gid] * k + 1; }\n"
	"kernel void sum_words(device const uint *b [[buffer(0)]], device atomic_uint *s [[buffer(1)]], constant uint &n [[buffer(2)]], uint gid [[thread_position_in_grid]]) {\n"
	"  if (gid < n) atomic_fetch_add_explicit(s, b[gid], memory_order_relaxed); }\n"
	"kernel void read_nil(device const uint *b [[buffer(5)]], device uint *out [[buffer(0)]]) { out[0] = b[0] + b[7] + 1; }\n"
	"kernel void busy(device uint *out [[buffer(0)]], constant uint &iters [[buffer(1)]], uint gid [[thread_position_in_grid]]) {\n"
	"  uint x = gid; for (uint i = 0; i < iters; i++) x = x * 1664525u + 1013904223u; out[gid] = x; }\n"
	"kernel void append(device atomic_uint *cnt [[buffer(0)]], device uint *log [[buffer(1)]], constant uint &idx [[buffer(2)]]) {\n"
	"  uint i = atomic_fetch_add_explicit(cnt, 1u, memory_order_relaxed); log[i] = idx; }\n"
	"kernel void inc(device uint *p [[buffer(0)]], uint gid [[thread_position_in_grid]]) { p[gid] += 1; }\n"
	"kernel void tg_initial(device uint *out [[buffer(0)]], device const uint *never [[buffer(1)]], uint l [[thread_index_in_threadgroup]]) {\n"
	"  threadgroup uint t[256]; if (l == never[0]) t[l] = 5; threadgroup_barrier(mem_flags::mem_threadgroup); out[l] = t[l]; }\n"
	"kernel void refl(device float *out [[buffer(0)]], device const float *unused_in [[buffer(1)]], constant uint &n [[buffer(2)]],\n"
	"  threadgroup float *tg [[threadgroup(0)]], uint i [[thread_position_in_grid]], uint l [[thread_index_in_threadgroup]]) {\n"
	"  tg[l] = float(n); threadgroup_barrier(mem_flags::mem_threadgroup); out[i] = tg[l ^ 1]; }\n"
	"kernel void read_addr(device const ulong *addrs [[buffer(0)]], device uint *out [[buffer(1)]], uint i [[thread_position_in_grid]]) {\n"
	"  out[i] = *(device const uint *)addrs[i]; }\n";

static id<MTLDevice> dev;
static id<MTLCommandQueue> queue;
static id<MTLLibrary> lib;
static int fails, passes;

static void result(int id, BOOL ok, NSString *fmt, ...) NS_FORMAT_FUNCTION(3, 4);
static void result(int id, BOOL ok, NSString *fmt, ...)
{
	va_list ap;
	va_start(ap, fmt);
	NSString *s = [[NSString alloc] initWithFormat:fmt arguments:ap];
	va_end(ap);
	printf("%s RT-1-%02d %s\n", ok ? "PASS" : "FAIL", id, s.UTF8String);
	fflush(stdout);
	if (ok) passes++; else fails++;
}

static id<MTLComputePipelineState> pso(NSString *name)
{
	static NSMutableDictionary *cache;
	if (!cache) cache = [NSMutableDictionary dictionary];
	if (cache[name]) return cache[name];
	NSError *e = nil;
	id<MTLComputePipelineState> p = [dev newComputePipelineStateWithFunction:[lib newFunctionWithName:name] error:&e];
	if (!p) printf("pipeline %s: %s\n", name.UTF8String, e.description.UTF8String);
	if (p) cache[name] = p;
	return p;
}

static id<MTLBuffer> buf(NSUInteger len) { return [dev newBufferWithLength:len options:MTLResourceStorageModeShared]; }

// one dispatch in its own command buffer, waited for
static id<MTLCommandBuffer> run1(NSString *k, NSArray *bufs, MTLSize grid, MTLSize tg, BOOL threads)
{
	id<MTLCommandBuffer> cb = [queue commandBuffer];
	id<MTLComputeCommandEncoder> e = [cb computeCommandEncoder];
	[e setComputePipelineState:pso(k)];
	for (NSUInteger i = 0; i < bufs.count; i++)
		if (bufs[i] != [NSNull null]) [e setBuffer:bufs[i] offset:0 atIndex:i];
	if (threads) [e dispatchThreads:grid threadsPerThreadgroup:tg];
	else [e dispatchThreadgroups:grid threadsPerThreadgroup:tg];
	[e endEncoding];
	[cb commit];
	[cb waitUntilCompleted];
	return cb;
}

static uint64_t footprint(void)
{
	task_vm_info_data_t i;
	mach_msg_type_number_t n = TASK_VM_INFO_COUNT;
	return task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&i, &n) == KERN_SUCCESS ? i.phys_footprint : 0;
}

static uint32_t busyIters; // ~50 ms on one thread

static void encodeBusy(id<MTLCommandBuffer> cb, id<MTLBuffer> out, uint32_t iters)
{
	id<MTLComputeCommandEncoder> e = [cb computeCommandEncoder];
	[e setComputePipelineState:pso(@"busy")];
	[e setBuffer:out offset:0 atIndex:0];
	[e setBytes:&iters length:4 atIndex:1];
	[e dispatchThreads:MTLSizeMake(1, 1, 1) threadsPerThreadgroup:MTLSizeMake(1, 1, 1)];
	[e endEncoding];
}

static void calibrate(void)
{
	id<MTLBuffer> o = buf(64);
	(void)pso(@"busy"); // the pipeline is made before the timing
	uint32_t it = 1 << 16;
	for (;;) {
		id<MTLCommandBuffer> cb = [queue commandBuffer];
		encodeBusy(cb, o, it);
		CFTimeInterval t0 = CACurrentMediaTime();
		[cb commit];
		[cb waitUntilCompleted];
		double t = CACurrentMediaTime() - t0;
		if (t > 0.02 || it >= (1u << 30)) { // times 4 once more is 0: without an end on a card that does nothing
			busyIters = (uint32_t)(it * (0.05 / t));
			printf("busy kernel: %u iterations for ~50 ms\n", busyIters);
			return;
		}
		it *= 4;
	}
}

// runs this binary with ARGS and extra environment; its stdout; *status: wait status, -1 if killed after the timeout
static NSString *child(NSArray<NSString *> *args, NSDictionary<NSString *, NSString *> *env, double timeout, int *status, double *secs)
{
	char path[4096];
	uint32_t n = sizeof path;
	_NSGetExecutablePath(path, &n);
	int fds[2];
	pipe(fds);
	posix_spawn_file_actions_t fa;
	posix_spawn_file_actions_init(&fa);
	posix_spawn_file_actions_adddup2(&fa, fds[1], 1);
	posix_spawn_file_actions_addclose(&fa, fds[0]);
	NSMutableArray *av = [NSMutableArray arrayWithObject:@(path)];
	[av addObjectsFromArray:args];
	char *cargv[16];
	for (NSUInteger i = 0; i < av.count && i < 15; i++) cargv[i] = (char *)[av[i] UTF8String];
	cargv[MIN(av.count, 15)] = NULL;
	NSMutableArray *ev = [NSMutableArray array];
	for (char **e = *_NSGetEnviron(); *e; e++) [ev addObject:@(*e)];
	for (NSString *k in env) [ev addObject:[NSString stringWithFormat:@"%@=%@", k, env[k]]];
	char **cenv = calloc(ev.count + 1, sizeof(char *));
	for (NSUInteger i = 0; i < ev.count; i++) cenv[i] = (char *)[ev[i] UTF8String];
	pid_t pid;
	CFTimeInterval t0 = CACurrentMediaTime();
	int r = posix_spawn(&pid, path, &fa, NULL, cargv, cenv);
	close(fds[1]);
	free(cenv);
	if (r) { close(fds[0]); *status = -2; return @""; }
	NSMutableData *out = [NSMutableData data];
	fcntl(fds[0], F_SETFL, O_NONBLOCK);
	*status = -1;
	for (;;) {
		char b[4096];
		ssize_t k;
		while ((k = read(fds[0], b, sizeof b)) > 0) [out appendBytes:b length:k];
		int st;
		if (waitpid(pid, &st, WNOHANG) == pid) {
			*status = st;
			while ((k = read(fds[0], b, sizeof b)) > 0) [out appendBytes:b length:k];
			break;
		}
		if (CACurrentMediaTime() - t0 > timeout) {
			kill(pid, SIGKILL);
			waitpid(pid, &st, 0);
			break;
		}
		usleep(5000);
	}
	*secs = CACurrentMediaTime() - t0;
	close(fds[0]);
	return [[NSString alloc] initWithData:out encoding:NSUTF8StringEncoding];
}

static NSUInteger crashReports(void)
{
	NSUInteger c = 0;
	for (NSString *dir in @[@"/Library/Logs/DiagnosticReports", [NSHomeDirectory() stringByAppendingPathComponent:@"Library/Logs/DiagnosticReports"]])
		for (NSString *f in [[NSFileManager defaultManager] contentsOfDirectoryAtPath:dir error:nil])
			if ([f hasPrefix:@"rttest"]) c++;
	return c;
}

static BOOL mul3ok(void)
{
	id<MTLBuffer> o = buf(4096);
	id<MTLCommandBuffer> cb = run1(@"mul3", @[o], MTLSizeMake(1024, 1, 1), MTLSizeMake(64, 1, 1), YES);
	for (uint32_t i = 0; i < 1024; i++) if (((uint32_t *)o.contents)[i] != i * 3) return NO;
	return cb.status == MTLCommandBufferStatusCompleted;
}

// the child halves of RT-1-40/41/43; their exit status is the verdict, their stdout what they saw
static int childMain(int argc, char **argv)
{
	NSString *mode = @(argv[1]);
	if ([mode isEqualToString:@"--child40"]) { // B: decode the handle, GPU-wait for 1, then work
		NSMutableData *d = [NSMutableData data];
		const char *hex = argv[2];
		for (size_t i = 0; hex[i] && hex[i + 1]; i += 2) { unsigned v; sscanf(hex + i, "%2x", &v); uint8_t c = v; [d appendBytes:&c length:1]; }
		NSError *e = nil;
		MTLSharedEventHandle *h = [NSKeyedUnarchiver unarchivedObjectOfClass:[MTLSharedEventHandle class] fromData:d error:&e];
		id<MTLSharedEvent> ev = h ? [dev newSharedEventWithHandle:h] : nil;
		if (!ev) { printf("child: no event from the handle (%s)\n", e.description.UTF8String); return 2; }
		printf("child: event value %llu at start\n", ev.signaledValue);
		fflush(stdout);
		id<MTLBuffer> o = buf(4096);
		id<MTLCommandBuffer> cb = [queue commandBuffer];
		[cb encodeWaitForEvent:ev value:1];
		id<MTLComputeCommandEncoder> en = [cb computeCommandEncoder];
		[en setComputePipelineState:pso(@"mul3")];
		[en setBuffer:o offset:0 atIndex:0];
		[en dispatchThreads:MTLSizeMake(1024, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
		[en endEncoding];
		CFTimeInterval t0 = CACurrentMediaTime();
		[cb commit];
		[cb waitUntilCompleted];
		double ms = (CACurrentMediaTime() - t0) * 1000;
		BOOL right = YES;
		for (uint32_t i = 0; i < 1024; i++) if (((uint32_t *)o.contents)[i] != i * 3) right = NO;
		printf("child: completed after %.0f ms, status %ld, results %s, value %llu\n", ms, (long)cb.status, right ? "right" : "wrong", ev.signaledValue);
		return cb.status == MTLCommandBufferStatusCompleted && right && ev.signaledValue == 1 && ms > 300 ? 0 : 1;
	}
	if ([mode isEqualToString:@"--child41"]) { // device loss through the layer's test hook
		BOOL before = mul3ok();
		__block BOOL handler = NO;
		id<MTLCommandBuffer> cb = [queue commandBuffer];
		cb.label = @"lose";
		[cb addCompletedHandler:^(id<MTLCommandBuffer> c) { handler = YES; }];
		id<MTLComputeCommandEncoder> en = [cb computeCommandEncoder];
		[en setComputePipelineState:pso(@"mul3")];
		[en setBuffer:buf(4096) offset:0 atIndex:0];
		[en dispatchThreads:MTLSizeMake(1024, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
		[en endEncoding];
		[cb commit];
		[cb waitUntilCompleted];
		id<MTLCommandBuffer> later = [queue commandBuffer];
		[later commit];
		[later waitUntilCompleted];
		printf("child: before %d; lost: status %ld code %ld handler %d; later: status %ld\n", before, (long)cb.status, (long)cb.error.code,
		       handler, (long)later.status);
		return before && cb.status == MTLCommandBufferStatusError && cb.error.code == MTLCommandBufferErrorInternal && handler &&
		               later.status == MTLCommandBufferStatusError ? 0 : 1;
	}
	if ([mode isEqualToString:@"--child41w"]) { // the watchdog (ANATHEMA_METAL_WATCHDOG_MS from the parent)
		uint32_t iters = (uint32_t)strtoul(argv[2], NULL, 10);
		__block BOOL handler = NO;
		id<MTLCommandBuffer> cb = [queue commandBuffer];
		[cb addCompletedHandler:^(id<MTLCommandBuffer> c) { handler = YES; }];
		encodeBusy(cb, buf(64), iters);
		CFTimeInterval t0 = CACurrentMediaTime();
		[cb commit];
		[cb waitUntilCompleted];
		double ms = (CACurrentMediaTime() - t0) * 1000;
		id<MTLCommandBuffer> later = [queue commandBuffer];
		[later commit];
		[later waitUntilCompleted];
		printf("child: watchdog after %.0f ms: status %ld code %ld handler %d; later: status %ld\n", ms, (long)cb.status,
		       (long)cb.error.code, handler, (long)later.status);
		// a timeout ends that command buffer only: work after the slow one gets through, and its results are right
		id<MTLBuffer> out = buf(4096);
		id<MTLCommandBuffer> work = [queue commandBuffer];
		id<MTLBlitCommandEncoder> be = [work blitCommandEncoder];
		[be fillBuffer:out range:NSMakeRange(0, 4096) value:0x5a];
		[be endEncoding];
		[work commit];
		[work waitUntilCompleted];
		const uint8_t *o = out.contents;
		printf("child: work after it: status %ld, byte %02x\n", (long)work.status, o[4095]);
		return cb.status == MTLCommandBufferStatusError && cb.error.code == MTLCommandBufferErrorTimeout && handler &&
		               work.status == MTLCommandBufferStatusCompleted && o[0] == 0x5a && o[4095] == 0x5a ? 0 : 1;
	}
	if ([mode isEqualToString:@"--child43"]) { // ~2 s of GPU work in flight, then exit at once
		uint32_t iters = (uint32_t)strtoul(argv[2], NULL, 10);
		id<MTLCommandBuffer> cb = [queue commandBuffer];
		encodeBusy(cb, buf(64), iters);
		[cb commit];
		printf("child: committed, exiting\n");
		fflush(stdout);
		exit(0);
	}
	if ([mode isEqualToString:@"--child43b"]) // the next process
		return mul3ok() ? 0 : 1;
	printf("unknown child mode %s\n", argv[1]);
	return 3;
}

static BOOL want(NSSet *only, int n) { return !only.count || [only containsObject:@(n)]; }

int main(int argc, char **argv)
{
	@autoreleasepool {
		NSMutableSet *only = [NSMutableSet set];
		for (int i = 1; i < argc; i++) [only addObject:@(atoi(argv[i]))];
		dev = MTLCreateSystemDefaultDevice();
		if (!dev) { printf("FAIL no device\n"); return 100; }
		queue = [dev newCommandQueue];
		NSError *e = nil;
		MTLCompileOptions *co = [MTLCompileOptions new];
		co.mathMode = MTLMathModeSafe;
		lib = [dev newLibraryWithSource:kSource options:co error:&e];
		if (!lib) { printf("FAIL library: %s\n", e.description.UTF8String); return 100; }
		if (argc > 1 && !strncmp(argv[1], "--child", 7))
			return childMain(argc, argv);
		printf("device %s\n", dev.name.UTF8String);

		if (want(only, 1)) {
			id<MTLDevice> d2 = MTLCreateSystemDefaultDevice();
			NSArray *all = MTLCopyAllDevices();
			NSUInteger same = 0;
			for (id<MTLDevice> d in all) if (d == dev) same++;
			result(1, d2 == dev && same == 1 && dev.registryID && dev.name.length, @"same object %d, in all devices %lu time(s) of %lu, registryID 0x%llx, name '%@'",
			       d2 == dev, (unsigned long)same, (unsigned long)all.count, dev.registryID, dev.name);
		}
		if (want(only, 2)) {
			MTLSize m = dev.maxThreadsPerThreadgroup;
			NSUInteger tgm = dev.maxThreadgroupMemoryLength;
			result(2, m.width >= 256 && tgm >= 16384 && tgm <= 32768 && tgm % 16 == 0 && dev.maxBufferLength && dev.recommendedMaxWorkingSetSize,
			       @"maxThreads %lux%lux%lu tgmem %lu maxBuffer %lu unified %d workingSet %llu", (unsigned long)m.width, (unsigned long)m.height,
			       (unsigned long)m.depth, (unsigned long)tgm, (unsigned long)dev.maxBufferLength, dev.hasUnifiedMemory, dev.recommendedMaxWorkingSetSize);
		}
		if (want(only, 3)) {
			NSMutableString *s = [NSMutableString string];
			int fam[] = {1001, 1002, 1003, 1004, 1005, 1006, 1007, 1008, 1009, 1010, 1011, 2001, 2002, 3001, 3002, 3003, 5001, 5002};
			BOOL ok = YES;
			for (int i = 0; i < 18; i++) {
				BOOL y = [dev supportsFamily:(MTLGPUFamily)fam[i]];
				if (y) [s appendFormat:@"%d ", fam[i]];
				if (fam[i] == 5002 && y) ok = NO;
				if (fam[i] >= 1001 && fam[i] <= 1011 && y) ok = NO; // option (a): no Apple families
			}
			result(3, ok && [dev supportsFamily:MTLGPUFamilyMac2], @"YES for: %@", s);
		}
		if (want(only, 4)) {
			id<MTLBuffer> b = buf(4096);
			const uint8_t *p = b.contents;
			BOOL zero = YES;
			for (int i = 0; i < 4096; i++) if (p[i]) zero = NO;
			result(4, p && zero && b.contents == p, @"contents %p, zero %d", p, zero);
		}
		if (want(only, 5)) {
			id<MTLBuffer> pv = [dev newBufferWithLength:1 << 20 options:MTLResourceStorageModePrivate];
			id<MTLBuffer> sh = buf(1 << 20);
			memset(sh.contents, 0x77, 1 << 20);
			id<MTLCommandBuffer> cb = [queue commandBuffer];
			id<MTLBlitCommandEncoder> bl = [cb blitCommandEncoder];
			[bl copyFromBuffer:pv sourceOffset:0 toBuffer:sh destinationOffset:0 size:1 << 20];
			[bl endEncoding];
			[cb commit];
			[cb waitUntilCompleted];
			const uint8_t *p = sh.contents;
			long nz = 0;
			for (int i = 0; i < (1 << 20); i++) if (p[i]) nz++;
			result(5, pv && pv.contents == NULL && nz == 0, @"private contents %p, non-zero bytes after copy %ld", pv.contents, nz);
		}
		if (want(only, 6)) {
			uint8_t pat[3072];
			for (int i = 0; i < 3072; i++) pat[i] = (uint8_t)(i * 7 + 1);
			id<MTLBuffer> b = [dev newBufferWithBytes:pat length:3072 options:MTLResourceStorageModeShared];
			result(6, !memcmp(b.contents, pat, 3072), @"pattern intact");
		}
		if (want(only, 7)) {
			NSMutableArray *bs = [NSMutableArray array];
			BOOL ok = YES;
			uint64_t lo[100], hi[100];
			for (int i = 0; i < 100; i++) {
				NSUInteger len = 1 + arc4random_uniform(1 << 20);
				id<MTLBuffer> b = buf(len);
				*(uint32_t *)b.contents = 0x1000 + i;
				[bs addObject:b];
				lo[i] = b.gpuAddress;
				hi[i] = b.gpuAddress + len;
				if (!b.gpuAddress || b.gpuAddress % 16) ok = NO;
			}
			for (int i = 0; i < 100 && ok; i++)
				for (int j = 0; j < i; j++)
					if (lo[i] < hi[j] && lo[j] < hi[i]) ok = NO;
			id<MTLBuffer> addrs = buf(800), out = buf(400);
			for (int i = 0; i < 100; i++) ((uint64_t *)addrs.contents)[i] = lo[i];
			id<MTLCommandBuffer> cb = [queue commandBuffer];
			id<MTLComputeCommandEncoder> en = [cb computeCommandEncoder];
			[en setComputePipelineState:pso(@"read_addr")];
			[en setBuffer:addrs offset:0 atIndex:0];
			[en setBuffer:out offset:0 atIndex:1];
			for (id<MTLBuffer> b in bs) [en useResource:b usage:MTLResourceUsageRead];
			[en dispatchThreads:MTLSizeMake(100, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
			[en endEncoding];
			[cb commit];
			[cb waitUntilCompleted];
			int bad = 0;
			for (int i = 0; i < 100; i++) if (((uint32_t *)out.contents)[i] != 0x1000u + i) bad++;
			result(7, ok && !bad, @"addresses aligned/disjoint %d, reads through gpuAddress wrong: %d", ok, bad);
		}
		if (want(only, 8)) {
			BOOL ok = YES;
			MTLResourceOptions cache[] = {MTLResourceCPUCacheModeDefaultCache, MTLResourceCPUCacheModeWriteCombined};
			MTLResourceOptions stor[] = {MTLResourceStorageModeShared, MTLResourceStorageModePrivate, MTLResourceStorageModeManaged};
			MTLResourceOptions haz[] = {MTLResourceHazardTrackingModeDefault, MTLResourceHazardTrackingModeUntracked, MTLResourceHazardTrackingModeTracked};
			for (int c = 0; c < 2; c++) for (int s = 0; s < 3; s++) for (int h = 0; h < 3; h++) {
				id<MTLBuffer> b = [dev newBufferWithLength:256 options:cache[c] | stor[s] | haz[h] | (1u << 24)];
				if (!b || b.storageMode != (MTLStorageMode)(stor[s] >> MTLResourceStorageModeShift) ||
				    b.cpuCacheMode != (MTLCPUCacheMode)cache[c] ||
				    b.hazardTrackingMode != (h == 0 ? MTLHazardTrackingModeTracked : (MTLHazardTrackingMode)(haz[h] >> MTLResourceHazardTrackingModeShift)))
					ok = NO;
			}
			result(8, ok, @"18 combinations with bit 24");
		}
		if (want(only, 9)) {
			size_t len = 64 * 1024;
			uint32_t *mem = mmap(NULL, len, PROT_READ | PROT_WRITE, MAP_ANON | MAP_PRIVATE, -1, 0);
			for (int i = 0; i < (int)(len / 4); i++) mem[i] = i;
			__block int deallocs = 0;
			__block BOOL completed = NO, deallocAfter = NO;
			@autoreleasepool {
				id<MTLBuffer> b = [dev newBufferWithBytesNoCopy:mem length:len options:MTLResourceStorageModeShared deallocator:^(void *p, NSUInteger l) {
					deallocs++;
					deallocAfter = completed;
				}];
				id<MTLCommandBuffer> cb = [queue commandBuffer];
				id<MTLComputeCommandEncoder> en = [cb computeCommandEncoder];
				[en setComputePipelineState:pso(@"inc")];
				[en setBuffer:b offset:0 atIndex:0];
				[en dispatchThreads:MTLSizeMake(len / 4, 1, 1) threadsPerThreadgroup:MTLSizeMake(256, 1, 1)];
				[en endEncoding];
				[cb addCompletedHandler:^(id<MTLCommandBuffer> c) { completed = YES; }];
				[cb commit];
				[cb waitUntilCompleted];
				b = nil;
				cb = nil;
			}
			[NSThread sleepForTimeInterval:0.2];
			int bad = 0;
			for (int i = 0; i < (int)(len / 4); i++) if (mem[i] != (uint32_t)i + 1) bad++;
			result(9, !bad && deallocs == 1 && deallocAfter, @"wrong values %d, deallocator ran %d time(s), after completion %d", bad, deallocs, deallocAfter);
		}
		if (want(only, 10)) {
			id<MTLBuffer> o = buf(4 << 20);
			id<MTLCommandBuffer> cb = run1(@"mul3", @[o], MTLSizeMake(1 << 20, 1, 1), MTLSizeMake(256, 1, 1), YES);
			int bad = 0;
			for (uint32_t i = 0; i < (1u << 20); i++) if (((uint32_t *)o.contents)[i] != i * 3) bad++;
			result(10, !bad && cb.status == MTLCommandBufferStatusCompleted, @"wrong %d of 1048576", bad);
		}
		if (want(only, 11)) {
			id<MTLBuffer> o = buf(1024 * 8 * 16);
			memset(o.contents, 0xff, o.length);
			run1(@"tptg", @[o], MTLSizeMake(1000, 7, 1), MTLSizeMake(64, 4, 1), YES);
			uint32_t *v = o.contents;
			int written = 0, badT = 0;
			for (int y = 0; y < 8; y++)
				for (int x = 0; x < 1024; x++) {
					uint32_t *r = v + 4 * (y * 1024 + x);
					if (r[0] == 0xffffffff) continue;
					written++;
					uint32_t tx = x >= 960 ? 40 : 64, ty = y >= 4 ? 3 : 4;
					if (x >= 1000 || y >= 7 || r[0] != tx || r[1] != ty || r[2] != (uint32_t)x || r[3] != (uint32_t)y) badT++;
				}
			result(11, written == 7000 && !badT, @"%d entries written, %d wrong", written, badT);
		}
		if (want(only, 12)) {
			MTLSize sizes[] = {{1, 1, 1}, {32, 1, 1}, {33, 1, 1}, {80, 1, 1}, {256, 1, 1}, {1024, 1, 1}, {32, 32, 1}, {16, 8, 8}};
			NSMutableString *s = [NSMutableString string];
			BOOL ok = pso(@"mul3_3d").maxTotalThreadsPerThreadgroup >= 256;
			for (int k = 0; k < 8; k++) {
				MTLSize tg = sizes[k];
				if (tg.width * tg.height * tg.depth > pso(@"mul3_3d").maxTotalThreadsPerThreadgroup) { [s appendString:@"(skipped) "]; continue; }
				MTLSize grid = MTLSizeMake(tg.width * 3 + 1, tg.height * 2, tg.depth);
				id<MTLBuffer> o = buf(grid.width * grid.height * grid.depth * 4);
				run1(@"mul3_3d", @[o], grid, tg, YES);
				int bad = 0;
				for (NSUInteger i = 0; i < grid.width * grid.height * grid.depth; i++) if (((uint32_t *)o.contents)[i] != i * 3) bad++;
				if (bad) ok = NO;
				[s appendFormat:@"%lux%lux%lu:%d ", (unsigned long)tg.width, (unsigned long)tg.height, (unsigned long)tg.depth, bad];
			}
			result(12, ok, @"max %lu, wrong per size: %@", (unsigned long)pso(@"mul3_3d").maxTotalThreadsPerThreadgroup, s);
		}
		if (want(only, 13)) {
			id<MTLBuffer> o = buf(256);
			run1(@"simdw", @[o], MTLSizeMake(64, 1, 1), MTLSizeMake(64, 1, 1), YES);
			result(13, pso(@"simdw").threadExecutionWidth == 32 && ((uint32_t *)o.contents)[0] == 32 && ((uint32_t *)o.contents)[63] == 32,
			       @"threadExecutionWidth %lu, kernel %u", (unsigned long)pso(@"simdw").threadExecutionWidth, ((uint32_t *)o.contents)[0]);
		}
		if (want(only, 14)) {
			NSUInteger groups = 200000;
			id<MTLBuffer> o = buf(groups * 32 * 4);
			run1(@"mul3", @[o], MTLSizeMake(groups, 1, 1), MTLSizeMake(32, 1, 1), NO);
			int bad = 0;
			for (NSUInteger i = 0; i < groups * 32; i++) if (((uint32_t *)o.contents)[i] != i * 3) bad++;
			result(14, !bad, @"200000 groups, wrong %d", bad);
		}
		if (want(only, 15)) {
			id<MTLBuffer> ind = buf(64), cnt = buf(4), ids = buf(64 * 8);
			id<MTLCommandBuffer> cb = [queue commandBuffer];
			id<MTLComputeCommandEncoder> en = [cb computeCommandEncoder];
			[en setComputePipelineState:pso(@"write_ind")];
			[en setBuffer:ind offset:0 atIndex:0];
			[en dispatchThreads:MTLSizeMake(1, 1, 1) threadsPerThreadgroup:MTLSizeMake(1, 1, 1)];
			[en setComputePipelineState:pso(@"group_ids")];
			[en setBuffer:cnt offset:0 atIndex:0];
			[en setBuffer:ids offset:0 atIndex:1];
			[en dispatchThreadgroupsWithIndirectBuffer:ind indirectBufferOffset:16 threadsPerThreadgroup:MTLSizeMake(8, 1, 1)];
			[en endEncoding];
			[cb commit];
			[cb waitUntilCompleted];
			uint32_t n = *(uint32_t *)cnt.contents;
			int seen[17][3] = {{0}}, bad = 0;
			for (uint32_t i = 0; i < n && i < 64; i++) {
				uint32_t gx = ((uint32_t *)ids.contents)[2 * i], gy = ((uint32_t *)ids.contents)[2 * i + 1];
				if (gx < 17 && gy < 3) seen[gx][gy]++; else bad++;
			}
			for (int x = 0; x < 17; x++) for (int y = 0; y < 3; y++) if (seen[x][y] != 1) bad++;
			result(15, n == 51 && !bad, @"%u groups ran, %d wrong", n, bad);
		}
		if (want(only, 16)) {
			int bad = 0;
			for (int rep = 0; rep < 1000 && !bad; rep++) {
				uint32_t n = 1 + arc4random_uniform(4096), k1 = 3, k2 = 5;
				id<MTLBuffer> x = buf(n * 4), y = buf(n * 4), z = buf(n * 4);
				for (uint32_t i = 0; i < n; i++) ((uint32_t *)x.contents)[i] = i;
				id<MTLCommandBuffer> cb = [queue commandBuffer];
				id<MTLComputeCommandEncoder> en = [cb computeCommandEncoder];
				[en setComputePipelineState:pso(@"affine")];
				[en setBuffer:x offset:0 atIndex:0]; [en setBuffer:y offset:0 atIndex:1]; [en setBytes:&k1 length:4 atIndex:2];
				[en dispatchThreads:MTLSizeMake(n, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
				[en setBuffer:y offset:0 atIndex:0]; [en setBuffer:z offset:0 atIndex:1]; [en setBytes:&k2 length:4 atIndex:2];
				[en dispatchThreads:MTLSizeMake(n, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
				[en setBuffer:z offset:0 atIndex:0]; [en setBuffer:x offset:0 atIndex:1]; [en setBytes:&k1 length:4 atIndex:2];
				[en dispatchThreads:MTLSizeMake(n, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
				[en endEncoding];
				[cb commit];
				[cb waitUntilCompleted];
				for (uint32_t i = 0; i < n; i++) if (((uint32_t *)x.contents)[i] != ((i * 3 + 1) * 5 + 1) * 3 + 1) bad++;
			}
			result(16, !bad, @"1000 chains, wrong %d", bad);
		}
		if (want(only, 17)) {
			id<MTLBuffer> x = buf(4096), y = buf(4096), z = buf(4096), w = buf(4096);
			for (int i = 0; i < 1024; i++) ((uint32_t *)x.contents)[i] = i, ((uint32_t *)z.contents)[i] = 2 * i;
			uint32_t k = 2;
			id<MTLCommandBuffer> cb = [queue commandBuffer];
			id<MTLComputeCommandEncoder> en = [cb computeCommandEncoderWithDispatchType:MTLDispatchTypeConcurrent];
			[en setComputePipelineState:pso(@"affine")];
			[en setBytes:&k length:4 atIndex:2];
			[en setBuffer:x offset:0 atIndex:0]; [en setBuffer:y offset:0 atIndex:1];
			[en dispatchThreads:MTLSizeMake(1024, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
			[en setBuffer:z offset:0 atIndex:0]; [en setBuffer:w offset:0 atIndex:1];
			[en dispatchThreads:MTLSizeMake(1024, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
			[en memoryBarrierWithScope:MTLBarrierScopeBuffers];
			[en setBuffer:y offset:0 atIndex:0]; [en setBuffer:x offset:0 atIndex:1];
			[en dispatchThreads:MTLSizeMake(1024, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
			[en endEncoding];
			[cb commit];
			[cb waitUntilCompleted];
			int bad = 0;
			for (int i = 0; i < 1024; i++) if (((uint32_t *)x.contents)[i] != (uint32_t)((i * 2 + 1) * 2 + 1) || ((uint32_t *)w.contents)[i] != (uint32_t)(4 * i + 1)) bad++;
			result(17, !bad, @"wrong %d", bad);
		}
		if (want(only, 18)) {
			id<MTLBuffer> a = buf(4096), bb = buf(4096), c = buf(4096);
			for (int i = 0; i < 1024; i++) ((uint32_t *)a.contents)[i] = i;
			uint32_t k = 3;
			id<MTLCommandBuffer> cb = [queue commandBuffer];
			id<MTLComputeCommandEncoder> en = [cb computeCommandEncoder];
			[en setComputePipelineState:pso(@"affine")];
			[en setBuffer:a offset:0 atIndex:0]; [en setBuffer:a offset:0 atIndex:1]; [en setBytes:&k length:4 atIndex:2];
			[en dispatchThreads:MTLSizeMake(1024, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
			[en endEncoding];
			id<MTLBlitCommandEncoder> bl = [cb blitCommandEncoder];
			[bl copyFromBuffer:a sourceOffset:0 toBuffer:bb destinationOffset:0 size:4096];
			[bl endEncoding];
			en = [cb computeCommandEncoder];
			[en setComputePipelineState:pso(@"affine")];
			[en setBuffer:bb offset:0 atIndex:0]; [en setBuffer:c offset:0 atIndex:1]; [en setBytes:&k length:4 atIndex:2];
			[en dispatchThreads:MTLSizeMake(1024, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
			[en endEncoding];
			[cb commit];
			[cb waitUntilCompleted];
			int bad = 0;
			for (int i = 0; i < 1024; i++) if (((uint32_t *)c.contents)[i] != (uint32_t)((i * 3 + 1) * 3 + 1)) bad++;
			result(18, !bad, @"wrong %d", bad);
		}
		if (want(only, 19)) {
			NSUInteger lens[] = {4, 4096, 65536, 1 << 20};
			NSMutableString *s = [NSMutableString string];
			BOOL ok = YES;
			for (int k = 0; k < 4; k++) {
				NSUInteger n = lens[k] / 4;
				uint32_t *data = malloc(lens[k]);
				uint64_t want = 0;
				for (NSUInteger i = 0; i < n; i++) { data[i] = (uint32_t)(i % 7); want += data[i]; }
				id<MTLBuffer> sum = buf(4);
				uint32_t nn = (uint32_t)n;
				id<MTLCommandBuffer> cb = [queue commandBuffer];
				id<MTLComputeCommandEncoder> en = [cb computeCommandEncoder];
				[en setComputePipelineState:pso(@"sum_words")];
				[en setBytes:data length:lens[k] atIndex:0];
				[en setBuffer:sum offset:0 atIndex:1];
				[en setBytes:&nn length:4 atIndex:2];
				[en dispatchThreads:MTLSizeMake(n, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
				[en endEncoding];
				[cb commit];
				[cb waitUntilCompleted];
				uint32_t got = *(uint32_t *)sum.contents;
				if (got != (uint32_t)want) ok = NO;
				[s appendFormat:@"%lu:%u/%llu ", (unsigned long)lens[k], got, want];
				free(data);
			}
			result(19, ok, @"%@", s);
		}
		if (want(only, 20)) {
			id<MTLBuffer> o = buf(16);
			id<MTLCommandBuffer> cb = run1(@"read_nil", @[o], MTLSizeMake(1, 1, 1), MTLSizeMake(1, 1, 1), YES);
			result(20, ((uint32_t *)o.contents)[0] == 1 && cb.status == MTLCommandBufferStatusCompleted, @"read %u (want 1), status %ld",
			       ((uint32_t *)o.contents)[0] - 1, (long)cb.status);
		}
		if (want(only, 21)) {
			id<MTLBuffer> o = buf(1024), never = buf(4);
			memset(o.contents, 0xff, 1024);
			*(uint32_t *)never.contents = 0xffffffff;
			run1(@"tg_initial", @[o, never], MTLSizeMake(1, 1, 1), MTLSizeMake(256, 1, 1), NO);
			int nz = 0;
			for (int i = 0; i < 256; i++) if (((uint32_t *)o.contents)[i]) nz++;
			result(21, nz == 0, @"non-zero %d", nz);
		}
		if (want(only, 22)) {
			id<MTLBuffer> a = buf(2048), bb = buf(2048);
			for (int i = 0; i < 2048; i++) ((uint8_t *)a.contents)[i] = (uint8_t)i, ((uint8_t *)bb.contents)[i] = 0x11;
			uint8_t want[2048];
			memset(want, 0x11, 2048);
			id<MTLCommandBuffer> cb = [queue commandBuffer];
			id<MTLBlitCommandEncoder> bl = [cb blitCommandEncoder];
			[bl copyFromBuffer:a sourceOffset:1 toBuffer:bb destinationOffset:5 size:1]; want[5] = 1;
			[bl copyFromBuffer:a sourceOffset:7 toBuffer:bb destinationOffset:11 size:3]; want[11] = 7; want[12] = 8; want[13] = 9;
			[bl copyFromBuffer:a sourceOffset:100 toBuffer:bb destinationOffset:201 size:5]; for (int i = 0; i < 5; i++) want[201 + i] = (uint8_t)(100 + i);
			[bl fillBuffer:bb range:NSMakeRange(1027, 1021) value:0xA5]; for (int i = 1027; i < 2048; i++) want[i] = 0xA5;
			[bl fillBuffer:bb range:NSMakeRange(3, 2) value:0xA5]; want[3] = want[4] = 0xA5;
			[bl fillBuffer:bb range:NSMakeRange(300, 700) value:0x5A]; for (int i = 300; i < 1000; i++) want[i] = 0x5A;
			[bl endEncoding];
			[cb commit];
			[cb waitUntilCompleted];
			int bad = 0;
			for (int i = 0; i < 2048; i++) if (((uint8_t *)bb.contents)[i] != want[i]) bad++;
			result(22, !bad, @"wrong bytes %d", bad);
		}
		calibrate();
		if (want(only, 23)) {
			id<MTLBuffer> o = buf(64);
			id<MTLCommandBuffer> cb = [queue commandBuffer];
			encodeBusy(cb, o, busyIters);
			__block _Atomic int stop = 0;
			__block NSMutableArray *seen = [NSMutableArray array];
			NSThread *th = [[NSThread alloc] initWithBlock:^{
				long last = -1;
				while (!atomic_load(&stop)) {
					long s = cb.status;
					if (s != last) { @synchronized(seen) { [seen addObject:@(s)]; } last = s; }
				}
			}];
			[th start];
			[NSThread sleepForTimeInterval:0.01];
			[cb enqueue];
			[NSThread sleepForTimeInterval:0.01];
			[cb commit];
			[cb waitUntilCompleted];
			[NSThread sleepForTimeInterval:0.01];
			atomic_store(&stop, 1);
			BOOL ok = YES;
			long prev = -1;
			@synchronized(seen) {
				for (NSNumber *n in seen) { if (n.longValue < prev) ok = NO; prev = n.longValue; }
			}
			result(23, ok && prev == MTLCommandBufferStatusCompleted, @"observed %@", [seen componentsJoinedByString:@","]);
		}
		if (want(only, 24)) {
			id<MTLBuffer> o = buf(64);
			id<MTLCommandBuffer> cb = [queue commandBuffer];
			encodeBusy(cb, o, busyIters / 5);
			NSMutableArray *log = [NSMutableArray array];
			for (int i = 0; i < 3; i++) {
				[cb addScheduledHandler:^(id<MTLCommandBuffer> c) { @synchronized(log) { [log addObject:[NSString stringWithFormat:@"s%d:%ld", i, (long)c.status]]; } }];
				[cb addCompletedHandler:^(id<MTLCommandBuffer> c) { @synchronized(log) { [log addObject:[NSString stringWithFormat:@"c%d:%ld", i, (long)c.status]]; } }];
			}
			[cb commit];
			[cb waitUntilCompleted];
			NSString *s = [log componentsJoinedByString:@" "];
			BOOL ok = log.count == 6;
			for (int i = 0; i < 6 && ok; i++) {
				NSString *e = log[i];
				ok = [e hasPrefix:[NSString stringWithFormat:@"%c%d", i < 3 ? 's' : 'c', i % 3]] &&
				     (i < 3 ? [e substringFromIndex:3].intValue >= 3 : [e substringFromIndex:3].intValue == 4);
			}
			result(24, ok, @"%@", s);
		}
		if (want(only, 25)) {
			id<MTLBuffer> cnt = buf(4), log = buf(400);
			NSMutableArray *order = [NSMutableArray array];
			id<MTLCommandBuffer> last = nil;
			for (uint32_t i = 0; i < 50; i++) {
				id<MTLCommandBuffer> cb = [queue commandBuffer];
				id<MTLComputeCommandEncoder> en = [cb computeCommandEncoder];
				[en setComputePipelineState:pso(@"append")];
				[en setBuffer:cnt offset:0 atIndex:0]; [en setBuffer:log offset:0 atIndex:1]; [en setBytes:&i length:4 atIndex:2];
				[en dispatchThreads:MTLSizeMake(1, 1, 1) threadsPerThreadgroup:MTLSizeMake(1, 1, 1)];
				[en endEncoding];
				[cb addCompletedHandler:^(id<MTLCommandBuffer> c) { @synchronized(order) { [order addObject:@(i)]; } }];
				[cb commit];
				last = cb;
			}
			[last waitUntilCompleted];
			int bad = 0;
			for (uint32_t i = 0; i < 50; i++) if (((uint32_t *)log.contents)[i] != i || [order[i] unsignedIntValue] != i) bad++;
			result(25, !bad && order.count == 50, @"out of order %d", bad);
		}
		if (want(only, 26)) {
			id<MTLBuffer> cnt = buf(4), log = buf(64);
			id<MTLCommandBuffer> A = [queue commandBuffer], B = [queue commandBuffer];
			NSMutableArray *order = [NSMutableArray array];
			uint32_t ia = 1, ib = 2;
			for (int k = 0; k < 2; k++) {
				id<MTLCommandBuffer> cb = k ? B : A;
				id<MTLComputeCommandEncoder> en = [cb computeCommandEncoder];
				[en setComputePipelineState:pso(@"append")];
				[en setBuffer:cnt offset:0 atIndex:0]; [en setBuffer:log offset:0 atIndex:1]; [en setBytes:k ? &ib : &ia length:4 atIndex:2];
				[en dispatchThreads:MTLSizeMake(1, 1, 1) threadsPerThreadgroup:MTLSizeMake(1, 1, 1)];
				[en endEncoding];
				[cb addCompletedHandler:^(id<MTLCommandBuffer> c) { @synchronized(order) { [order addObject:k ? @"B" : @"A"]; } }];
			}
			[A enqueue];
			[B enqueue];
			[B commit];
			[NSThread sleepForTimeInterval:0.02];
			[A commit];
			[B waitUntilCompleted];
			uint32_t *l = log.contents;
			result(26, l[0] == 1 && l[1] == 2 && [[order componentsJoinedByString:@""] isEqualToString:@"AB"], @"GPU order %u,%u handlers %@",
			       l[0], l[1], [order componentsJoinedByString:@""]);
		}
		if (want(only, 27)) {
			__block BOOL flag = NO;
			id<MTLCommandBuffer> cb = [queue commandBuffer];
			encodeBusy(cb, buf(64), 1000);
			[cb addCompletedHandler:^(id<MTLCommandBuffer> c) { [NSThread sleepForTimeInterval:0.05]; flag = YES; }];
			[cb commit];
			[cb waitUntilCompleted];
			result(27, flag, @"flag set when the wait returned: %d", flag);
		}
		if (want(only, 28)) {
			__block BOOL inner = NO, made = NO;
			id<MTLCommandQueue> q2 = [dev newCommandQueue];
			id<MTLCommandBuffer> cb = [queue commandBuffer];
			encodeBusy(cb, buf(64), 1000);
			[cb addScheduledHandler:^(id<MTLCommandBuffer> c) {
				id<MTLCommandBuffer> other = [q2 commandBuffer];
				encodeBusy(other, buf(64), 1000);
				[other commit];
				[other waitUntilCompleted];
				inner = other.status == MTLCommandBufferStatusCompleted;
			}];
			[cb addCompletedHandler:^(id<MTLCommandBuffer> c) {
				id<MTLCommandBuffer> more = [q2 commandBuffer];
				encodeBusy(more, buf(64), 1000);
				[more commit];
				made = YES;
			}];
			[cb commit];
			[cb waitUntilCompleted];
			result(28, inner && made, @"handler committed and waited %d, completed handler committed %d", inner, made);
		}
		if (want(only, 29)) {
			id<MTLCommandQueue> q2 = [dev newCommandQueue];
			id<MTLCommandBuffer> A = [queue commandBuffer];
			encodeBusy(A, buf(64), 1000);
			__block CFTimeInterval handlerEnd = 0;
			[A addCompletedHandler:^(id<MTLCommandBuffer> c) { [NSThread sleepForTimeInterval:0.5]; handlerEnd = CACurrentMediaTime(); }];
			[A commit];
			NSMutableArray *others = [NSMutableArray array];
			for (int i = 0; i < 4; i++) {
				id<MTLCommandBuffer> c = [q2 commandBuffer];
				encodeBusy(c, buf(64), 1000);
				[c commit];
				[others addObject:c];
			}
			CFTimeInterval doneAt = 0;
			for (id<MTLCommandBuffer> c in others) { [c waitUntilCompleted]; doneAt = CACurrentMediaTime(); }
			[A waitUntilCompleted];
			result(29, doneAt < handlerEnd - 0.2, @"others done %.0f ms before A's handler returned", (handlerEnd - doneAt) * 1e3);
		}
		if (want(only, 30)) {
			id<MTLCommandQueue> q = [dev newCommandQueueWithMaxCommandBufferCount:2];
			id<MTLCommandBuffer> c1 = [q commandBuffer], c2 = [q commandBuffer];
			(void)c2;
			__block CFTimeInterval got3 = 0;
			dispatch_semaphore_t done = dispatch_semaphore_create(0);
			dispatch_async(dispatch_get_global_queue(0, 0), ^{
				id<MTLCommandBuffer> c3 = [q commandBuffer];
				got3 = CACurrentMediaTime();
				(void)c3;
				dispatch_semaphore_signal(done);
			});
			[NSThread sleepForTimeInterval:0.1];
			BOOL blocked = got3 == 0;
			CFTimeInterval commitAt = CACurrentMediaTime();
			encodeBusy(c1, buf(64), 1000);
			[c1 commit];
			long w = dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC));
			result(30, blocked && !w && got3 >= commitAt, @"third blocked %d, unblocked after the completion %d", blocked, !w && got3 >= commitAt);
		}
		if (want(only, 31)) {
			id<MTLCommandBuffer> cb = [queue commandBuffer];
			encodeBusy(cb, buf(64), busyIters * 2 / 5);
			__block CFTimeInterval s = 0, en = 0, now = 0;
			[cb addCompletedHandler:^(id<MTLCommandBuffer> c) { s = c.GPUStartTime; en = c.GPUEndTime; now = CACurrentMediaTime(); }];
			[cb commit];
			[cb waitUntilCompleted];
			result(31, s > 0 && s <= en && en <= now && cb.kernelStartTime <= cb.kernelEndTime, @"GPU %.1f ms (start %.3f end %.3f now %.3f)",
			       (en - s) * 1e3, s, en, now);
		}
		if (want(only, 32) || want(only, 33)) {
			for (int retained = 0; retained < 2; retained++) {
				__weak id<MTLBuffer> weakB = nil;
				__block BOOL aliveAtCompletion = NO;
				id<MTLBuffer> o = buf(4096);
				id<MTLCommandBuffer> cb = retained ? [queue commandBuffer] : [queue commandBufferWithUnretainedReferences];
				@autoreleasepool {
					id<MTLBuffer> b = buf(4096);
					weakB = b;
					id<MTLComputeCommandEncoder> en = [cb computeCommandEncoder];
					[en setComputePipelineState:pso(@"mul3")];
					[en setBuffer:retained ? b : o offset:0 atIndex:0];
					[en dispatchThreads:MTLSizeMake(1024, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
					[en endEncoding];
					b = nil;
				}
				__weak id<MTLBuffer> *wp = &weakB;
				[cb addCompletedHandler:^(id<MTLCommandBuffer> c) { aliveAtCompletion = *wp != nil; }];
				BOOL aliveBeforeCommit = weakB != nil;
				[cb commit];
				[cb waitUntilCompleted];
				cb = nil;
				[NSThread sleepForTimeInterval:0.05];
				if (retained)
					result(33, aliveBeforeCommit && aliveAtCompletion && weakB == nil, @"retained: alive before commit %d, at completion %d, gone after %d",
					       aliveBeforeCommit, aliveAtCompletion, weakB == nil);
				else
					result(32, !aliveBeforeCommit, @"unretained: the buffer the command buffer does not use was freed at once %d", !aliveBeforeCommit);
			}
		}
		if (want(only, 34)) {
			id<MTLCommandQueue> q1 = [dev newCommandQueue], q2 = [dev newCommandQueue];
			id<MTLFence> f = [dev newFence];
			id<MTLBuffer> x = buf(4096), y = buf(4096);
			uint32_t k = 2;
			id<MTLCommandBuffer> writer = [q1 commandBuffer], reader = [q2 commandBuffer];
			id<MTLComputeCommandEncoder> en = [writer computeCommandEncoder];
			[en setComputePipelineState:pso(@"mul3")];
			[en setBuffer:x offset:0 atIndex:0];
			[en dispatchThreads:MTLSizeMake(1024, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
			[en updateFence:f];
			[en endEncoding];
			en = [reader computeCommandEncoder];
			[en waitForFence:f];
			[en setComputePipelineState:pso(@"affine")];
			[en setBuffer:x offset:0 atIndex:0]; [en setBuffer:y offset:0 atIndex:1]; [en setBytes:&k length:4 atIndex:2];
			[en dispatchThreads:MTLSizeMake(1024, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
			[en endEncoding];
			[reader commit];
			[writer commit];
			[reader waitUntilCompleted];
			[writer waitUntilCompleted];
			int bad = 0;
			for (int i = 0; i < 1024; i++) if (((uint32_t *)y.contents)[i] != (uint32_t)(i * 3 * 2 + 1)) bad++;
			result(34, !bad, @"reader wrong %d (fences across queues; reader committed first)", bad);
		}
		if (want(only, 35)) {
			id<MTLCommandQueue> q1 = [dev newCommandQueue], q2 = [dev newCommandQueue];
			id<MTLEvent> ev = [dev newEvent];
			id<MTLBuffer> cnt = buf(4), log = buf(64);
			uint32_t one = 1, two = 2;
			id<MTLCommandBuffer> c1 = [q1 commandBuffer], c2 = [q2 commandBuffer];
			[c1 encodeWaitForEvent:ev value:5];
			id<MTLComputeCommandEncoder> en = [c1 computeCommandEncoder];
			[en setComputePipelineState:pso(@"append")];
			[en setBuffer:cnt offset:0 atIndex:0]; [en setBuffer:log offset:0 atIndex:1]; [en setBytes:&one length:4 atIndex:2];
			[en dispatchThreads:MTLSizeMake(1, 1, 1) threadsPerThreadgroup:MTLSizeMake(1, 1, 1)];
			[en endEncoding];
			[c1 commit];
			[NSThread sleepForTimeInterval:0.05];
			en = [c2 computeCommandEncoder];
			[en setComputePipelineState:pso(@"append")];
			[en setBuffer:cnt offset:0 atIndex:0]; [en setBuffer:log offset:0 atIndex:1]; [en setBytes:&two length:4 atIndex:2];
			[en dispatchThreads:MTLSizeMake(1, 1, 1) threadsPerThreadgroup:MTLSizeMake(1, 1, 1)];
			[en endEncoding];
			[c2 encodeSignalEvent:ev value:5];
			[c2 commit];
			[c1 waitUntilCompleted];
			uint32_t *l = log.contents;
			result(35, l[0] == 2 && l[1] == 1, @"GPU order %u,%u", l[0], l[1]);
		}
		if (want(only, 36)) {
			BOOL ok = YES;
			NSMutableString *s = [NSMutableString string];
			for (int run = 0; run < 2; run++) {
				id<MTLSharedEvent> ev = [dev newSharedEvent];
				uint64_t a = run ? 7 : 10, b = run ? 10 : 7;
				id<MTLCommandBuffer> c1 = [queue commandBuffer], c2 = [queue commandBuffer];
				encodeBusy(c1, buf(64), 1000);
				[c1 encodeSignalEvent:ev value:a];
				encodeBusy(c2, buf(64), 1000);
				[c2 encodeSignalEvent:ev value:b];
				[c1 commit];
				[c2 commit];
				[c2 waitUntilCompleted];
				[s appendFormat:@"%llu ", ev.signaledValue];
				if (ev.signaledValue != 10) ok = NO;
			}
			result(36, ok, @"final values %@", s);
		}
		if (want(only, 37)) {
			id<MTLSharedEvent> ev = [dev newSharedEvent];
			id<MTLCommandBuffer> cb = [queue commandBuffer];
			[cb encodeWaitForEvent:ev value:3];
			encodeBusy(cb, buf(64), 1000);
			__block CFTimeInterval startAt = 0;
			[cb addScheduledHandler:^(id<MTLCommandBuffer> c) { startAt = CACurrentMediaTime(); }];
			[cb commit];
			[NSThread sleepForTimeInterval:0.1];
			CFTimeInterval setAt = CACurrentMediaTime();
			ev.signaledValue = 3;
			[cb waitUntilCompleted];
			result(37, startAt >= setAt && ev.signaledValue == 3, @"work scheduled %.1f ms after the CPU set the value", (startAt - setAt) * 1e3);
		}
		if (want(only, 38)) {
			id<MTLSharedEvent> ev = [dev newSharedEvent];
			MTLSharedEventListener *l = [[MTLSharedEventListener alloc] init];
			__block CFTimeInterval fired = 0, done = 0;
			[ev notifyListener:l atValue:1 block:^(id<MTLSharedEvent> e, uint64_t v) { fired = CACurrentMediaTime(); }];
			id<MTLCommandBuffer> cb = [queue commandBuffer];
			encodeBusy(cb, buf(64), 1000);
			[cb encodeSignalEvent:ev value:1];
			encodeBusy(cb, buf(64), busyIters * 4);
			[cb encodeSignalEvent:ev value:2];
			[cb addCompletedHandler:^(id<MTLCommandBuffer> c) { done = CACurrentMediaTime(); }];
			[cb commit];
			[cb waitUntilCompleted];
			result(38, fired > 0 && fired < done - 0.1, @"listener fired %.0f ms before completion", (done - fired) * 1e3);
		}
		if (want(only, 39)) {
			id<MTLSharedEvent> ev = [dev newSharedEvent];
			CFTimeInterval t0 = CACurrentMediaTime();
			BOOL r = [ev waitUntilSignaledValue:5 timeoutMS:50];
			double t = (CACurrentMediaTime() - t0) * 1e3;
			result(39, !r && t >= 45 && t < 500, @"returned %d after %.0f ms", r, t);
		}
		if (want(only, 42)) {
			NSMutableArray *bs = [NSMutableArray array];
			NSUInteger len = MIN(dev.maxBufferLength, (NSUInteger)1 << 30);
			for (int i = 0; i < 64; i++) {
				id<MTLBuffer> b = [dev newBufferWithLength:len options:MTLResourceStorageModePrivate];
				if (!b) break;
				[bs addObject:b];
			}
			NSUInteger n = bs.count;
			[bs removeAllObjects];
			id<MTLBuffer> again = [dev newBufferWithLength:len options:MTLResourceStorageModePrivate];
			result(42, n < 64 && again != nil, @"%lu buffers of %lu MiB before nil, allocation after release %d", (unsigned long)n,
			       (unsigned long)(len >> 20), again != nil);
		}
		if (want(only, 44)) {
			NSUInteger lens[] = {1, 255, 256, 257, 10000};
			BOOL ok = YES;
			for (int i = 0; i < 5; i++) {
				MTLSizeAndAlign sa = [dev heapBufferSizeAndAlignWithLength:lens[i] options:MTLResourceStorageModePrivate];
				if (sa.size != ((lens[i] + 255) & ~(NSUInteger)255) || sa.align != 256) ok = NO;
			}
			result(44, ok, @"round up to 256, align 256");
		}
		if (want(only, 40)) {
			id<MTLSharedEvent> ev = [dev newSharedEvent];
			MTLSharedEventHandle *h = [ev newSharedEventHandle];
			NSError *e = nil;
			NSData *d = h ? [NSKeyedArchiver archivedDataWithRootObject:h requiringSecureCoding:YES error:&e] : nil;
			NSMutableString *hex = [NSMutableString string];
			for (NSUInteger i = 0; i < d.length; i++) [hex appendFormat:@"%02x", ((const uint8_t *)d.bytes)[i]];
			__block int st = 0;
			__block double secs = 0;
			__block NSString *out = nil;
			dispatch_semaphore_t done = dispatch_semaphore_create(0);
			dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
				out = child(@[@"--child40", hex], @{}, 30, &st, &secs);
				dispatch_semaphore_signal(done);
			});
			usleep(1500 * 1000); // B is waiting on the GPU by now (its startup included)
			id<MTLCommandBuffer> cb = [queue commandBuffer];
			[cb encodeSignalEvent:ev value:1];
			[cb commit];
			[cb waitUntilCompleted];
			dispatch_semaphore_wait(done, DISPATCH_TIME_FOREVER);
			BOOL ok = h && d && WIFEXITED(st) && WEXITSTATUS(st) == 0 && ev.signaledValue == 1;
			result(40, ok, @"handle %d (%lu bytes NSSecureCoding; pipe, not XPC), A's value %llu; B: %@", h != nil, (unsigned long)d.length,
			       ev.signaledValue, [out stringByReplacingOccurrencesOfString:@"\n" withString:@" | "]);
		}
		if (want(only, 41)) {
			int st = 0, st2 = 0;
			double secs = 0, secs2 = 0;
			NSString *o1 = child(@[@"--child41"], @{@"ANATHEMA_METAL_TEST_LOSE": @"lose"}, 20, &st, &secs);
			NSString *o2 = child(@[@"--child41w", [NSString stringWithFormat:@"%u", busyIters * 40]], @{@"ANATHEMA_METAL_WATCHDOG_MS": @"500"}, 20, &st2, &secs2);
			BOOL ok = WIFEXITED(st) && !WEXITSTATUS(st) && secs < 10 && WIFEXITED(st2) && !WEXITSTATUS(st2) && secs2 < 10;
			result(41, ok, @"loss (test hook): %.1f s, %@; watchdog 500 ms on a ~2 s kernel: %.1f s, %@", secs,
			       [o1 stringByReplacingOccurrencesOfString:@"\n" withString:@" "], secs2, [o2 stringByReplacingOccurrencesOfString:@"\n" withString:@" "]);
		}
		if (want(only, 43)) {
			NSUInteger before = crashReports();
			int st = 0, st2 = 0;
			double secs = 0, secs2 = 0;
			NSString *o1 = child(@[@"--child43", [NSString stringWithFormat:@"%u", busyIters * 40]], @{}, 30, &st, &secs);
			sleep(3); // crash reports are written after the fact
			NSUInteger after = crashReports();
			(void)child(@[@"--child43b"], @{}, 30, &st2, &secs2);
			BOOL ok = WIFEXITED(st) && !WEXITSTATUS(st) && secs < 5 && after == before && WIFEXITED(st2) && !WEXITSTATUS(st2);
			result(43, ok, @"exit with ~2 s in flight: %s after %.2f s (%@), crash reports %lu -> %lu; next process %s",
			       WIFEXITED(st) ? "exited" : "killed/signalled", secs, [o1 stringByReplacingOccurrencesOfString:@"\n" withString:@" "],
			       (unsigned long)before, (unsigned long)after, WIFEXITED(st2) && !WEXITSTATUS(st2) ? "works" : "FAILS");
		}
		if (want(only, 57)) { // a long-running program: memory follows the command buffers in flight, not all it ever made
			id<MTLBuffer> n = buf(256);
			memset(n.contents, 0, n.length);
			uint64_t before = 0;
			for (uint32_t i = 0; i < 22000; i++) @autoreleasepool {
				if (i == 2000) before = footprint();
				id<MTLCommandBuffer> cb = [queue commandBuffer];
				for (int part = 0; part < 2; part++) { // the event ends a segment: two Vulkan command buffers
					id<MTLComputeCommandEncoder> e = [cb computeCommandEncoder];
					[e setComputePipelineState:pso(@"inc")];
					[e setBuffer:n offset:0 atIndex:0];
					[e dispatchThreads:MTLSizeMake(64, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
					[e endEncoding];
					if (!part) [cb encodeSignalEvent:[dev newSharedEvent] value:1];
				}
				[cb commit];
				if (i % 8 == 7) [cb waitUntilCompleted]; // up to 8 in flight
			}
			double grown = ((double)footprint() - (double)before) / 1048576;
			uint32_t bad = 0;
			for (int i = 0; i < 64; i++) bad += ((uint32_t *)n.contents)[i] != 44000; // each ran exactly once
			printf("%s T-MEM-57 20000 command buffers grew the program by %.1f MB (at most 16), %u of 64 counts wrong\n",
			       before && grown < 16 && !bad ? "PASS" : "FAIL", grown, bad);
			if (before && grown < 16 && !bad) passes++; else fails++;
		}
		if (want(only, 56)) { // T-AIR-56: reflection from the AIR metadata, air.arg_unused -> isUsed NO
			MTLComputePipelineReflection *r = nil;
			NSError *e = nil;
			id<MTLComputePipelineState> p = [dev newComputePipelineStateWithFunction:[lib newFunctionWithName:@"refl"]
			                                                                  options:MTLPipelineOptionBindingInfo | MTLPipelineOptionBufferTypeInfo
			                                                               reflection:&r error:&e];
			NSMutableString *s = [NSMutableString string];
			BOOL b0 = NO, b1 = NO, b2 = NO, t0 = NO;
			for (id<MTLBinding> b in r.bindings) {
				[s appendFormat:@"%@(type %ld idx %lu used %d access %ld) ", b.name, (long)b.type, (unsigned long)b.index, b.used, (long)b.access];
				if (b.type == MTLBindingTypeBuffer && b.index == 0 && b.used) b0 = YES;
				if (b.type == MTLBindingTypeBuffer && b.index == 1 && !b.used) b1 = YES;
				if (b.type == MTLBindingTypeBuffer && b.index == 2 && b.used && b.access == MTLBindingAccessReadOnly &&
				    [(id<MTLBufferBinding>)b bufferDataType] == MTLDataTypeUInt && [(id<MTLBufferBinding>)b bufferDataSize] == 4) b2 = YES;
				if (b.type == MTLBindingTypeThreadgroupMemory && b.index == 0) t0 = YES;
			}
			BOOL ok = p && b0 && b1 && b2 && t0;
			printf("%s T-AIR-56 %s\n", ok ? "PASS" : "FAIL", s.UTF8String);
			if (ok) passes++; else fails++;
		}
		printf("%d passed, %d failed\n", passes, fails);
		return fails;
	}
}
