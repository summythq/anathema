// SPDX-License-Identifier: MIT
// sevtest: MTLSharedEvent across processes and users (gpu-cleanroom spec 04 T4, design-shared-events.md tests 2-4).
// The handle travels as an NSKeyedArchiver file, as an app would send it over XPC.
//   sevtest serve FILE      make an event, write its handle; CPU-signal 1, wait for 2, GPU-signal 3, wait for 4
//   sevtest join FILE       import; wait for 1, CPU-signal 2, wait for 3 (a listener), GPU-signal 4
//   sevtest hold FILE SECS  import and keep it for SECS seconds
//   sevtest poke FILE V     import, signal V, exit          sevtest peek FILE   import, print the value
// Exit status 0 = every step seen within its timeout. One line per step.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>
#include <sys/stat.h>

static id<MTLDevice> dev;
static id<MTLCommandQueue> q;
static int fails;

static void step(BOOL ok, NSString *what)
{
	printf("%s %s\n", ok ? "ok  " : "FAIL", what.UTF8String);
	if (!ok) fails++;
}

static void gpuSignal(id<MTLSharedEvent> e, uint64_t v)
{
	id<MTLCommandBuffer> cb = [q commandBuffer];
	[cb encodeSignalEvent:e value:v];
	[cb commit];
	[cb waitUntilCompleted];
}

static id<MTLSharedEvent> import(NSString *file)
{
	NSData *d = [NSData dataWithContentsOfFile:file];
	NSError *err = nil;
	MTLSharedEventHandle *h = [NSKeyedUnarchiver unarchivedObjectOfClass:[MTLSharedEventHandle class] fromData:d error:&err];
	if (!h) { printf("FAIL handle from %s: %s\n", file.UTF8String, err.description.UTF8String); exit(2); }
	id<MTLSharedEvent> e = [dev newSharedEventWithHandle:h];
	if (!e) { printf("FAIL newSharedEventWithHandle\n"); exit(2); }
	return e;
}

int main(int argc, char **argv)
{
	@autoreleasepool {
		if (argc < 3) { fprintf(stderr, "usage: see the source\n"); return 2; }
		dev = MTLCreateSystemDefaultDevice();
		q = [dev newCommandQueue];
		NSString *mode = @(argv[1]), *file = @(argv[2]);
		printf("%s as uid %d\n", argv[1], getuid());
		if ([mode isEqual:@"serve"]) {
			id<MTLSharedEvent> e = [dev newSharedEvent];
			MTLSharedEventHandle *h = [e newSharedEventHandle];
			NSData *d = [NSKeyedArchiver archivedDataWithRootObject:h requiringSecureCoding:YES error:nil];
			[d writeToFile:file atomically:YES];
			chmod(argv[2], 0644);
			sleep(1);
			e.signaledValue = 1;
			step([e waitUntilSignaledValue:2 timeoutMS:20000], @"peer's CPU signal 2 seen");
			gpuSignal(e, 3);
			step(e.signaledValue >= 3, @"own GPU signal 3");
			step([e waitUntilSignaledValue:4 timeoutMS:20000], @"peer's GPU signal 4 seen");
		} else if ([mode isEqual:@"join"]) {
			id<MTLSharedEvent> e = import(file);
			step([e waitUntilSignaledValue:1 timeoutMS:20000], @"creator's CPU signal 1 seen");
			dispatch_semaphore_t got3 = dispatch_semaphore_create(0);
			MTLSharedEventListener *l = [[MTLSharedEventListener alloc] initWithDispatchQueue:dispatch_get_global_queue(0, 0)];
			CFTimeInterval __block t3 = 0;
			[e notifyListener:l atValue:3 block:^(id<MTLSharedEvent> ev, uint64_t v) { t3 = CACurrentMediaTime(); dispatch_semaphore_signal(got3); }];
			e.signaledValue = 2;
			CFTimeInterval t0 = CACurrentMediaTime();
			BOOL ok3 = !dispatch_semaphore_wait(got3, dispatch_time(DISPATCH_TIME_NOW, 20 * NSEC_PER_SEC));
			step(ok3, [NSString stringWithFormat:@"listener at 3 (creator's GPU signal) fired, %.1f ms after our signal 2", (t3 - t0) * 1e3]);
			gpuSignal(e, 4);
			step(e.signaledValue >= 4, @"own GPU signal 4");
		} else if ([mode isEqual:@"hold"] && argc > 3) {
			id<MTLSharedEvent> e = import(file);
			printf("holding value %llu\n", e.signaledValue);
			sleep(atoi(argv[3]));
			printf("value at the end %llu\n", e.signaledValue);
		} else if ([mode isEqual:@"poke"] && argc > 3) {
			id<MTLSharedEvent> e = import(file);
			uint64_t v = strtoull(argv[3], NULL, 0);
			e.signaledValue = v;
			step(e.signaledValue >= v, [NSString stringWithFormat:@"signalled %llu", v]);
		} else if ([mode isEqual:@"peek"]) {
			id<MTLSharedEvent> e = import(file);
			printf("value %llu\n", e.signaledValue);
		}
		printf("%s: %d failed\n", argv[1], fails);
		return fails;
	}
}
