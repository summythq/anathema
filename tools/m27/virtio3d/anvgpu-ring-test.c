// anvgpu-ring-test: black-box check of what the device does with a fence on a context ring that no Venus queue was
// ever bound to (ring 5 of a 64-ring Venus context), next to one on ring 0 (Venus' CPU timeline). Waits a while for
// each, then closes; run it twice and compare the kernel's log ("chains stranded in all") to see whether the device
// ever returns the first run's request after the context is destroyed (ANVGPU_PARAM_STRANDED counts them). MIT.
//   build: clang -target x86_64-apple-macos13 -isysroot SDK -fuse-ld=lld -I../kext/AnathemaFB anvgpu-ring-test.c \
//          -framework IOKit -framework CoreFoundation -o anvgpu-ring-test
#include "AnathemaVirtGPU.h"
#include <stdio.h>
#include <stdlib.h>

int main(int argc, char **argv)
{
	uint32_t ring = argc > 1 ? (uint32_t)atoi(argv[1]) : 5, waitMs = argc > 2 ? (uint32_t)atoi(argv[2]) : 3000;
	io_connect_t c;
	struct anvgpu_ctx_param p[2] = {{ANVGPU_CTX_CAPSET_ID, ANVGPU_CAPSET_VENUS}, {ANVGPU_CTX_NUM_RINGS, 64}};
	if (anvgpu_open(&c) || anvgpu_context_init(c, p, 2)) { printf("no venus context\n"); return 2; }
	uint32_t s0, s1;
	anvgpu_sync_create(c, 0, &s0);
	anvgpu_sync_create(c, 0, &s1);
	struct anvgpu_sync_point a = {s0, 0, 1}, b = {s1, 0, 1};
	struct anvgpu_execbuffer e = {ANVGPU_EXEC_RING_IDX, ring, 0, 0, 0, 0, 1, 0, (uint64_t)(uintptr_t)&a};
	uint64_t f = 0;
	kern_return_t kr = anvgpu_execbuffer(c, &e, &f);
	printf("ring %u: empty submit, fence %llu (0x%x)\n", ring, f, kr);
	kr = anvgpu_sync_wait(c, &a, 1, 1, (uint64_t)waitMs * 1000000, NULL);
	printf("ring %u: fence %s after %u ms (0x%x)\n", ring, kr ? "NOT back" : "back", waitMs, kr);
	e.ring_idx = 0;
	e.out_syncs = (uint64_t)(uintptr_t)&b;
	kr = anvgpu_execbuffer(c, &e, &f);
	kr |= anvgpu_sync_wait(c, &b, 1, 1, 2000000000ull, NULL);
	printf("ring 0: fence %llu %s (0x%x)\n", f, kr ? "NOT back" : "back", kr);
	printf("fences completed on this connection: %llu\n", anvgpu_getparam(c, ANVGPU_PARAM_FENCES_DONE));
	IOServiceClose(c);
	io_connect_t d;
	if (!anvgpu_open(&d)) {
		printf("fenced requests of closed contexts still out: %llu\n", anvgpu_getparam(d, ANVGPU_PARAM_STRANDED));
		IOServiceClose(d);
	}
	return 0;
}
