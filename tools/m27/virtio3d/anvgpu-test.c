// anvgpu-test: checks AnathemaFB's virtio-gpu 3D user client (AnathemaVirtGPU.h) in a macOS guest on QEMU's
// virtio-vga-gl / virtio-gpu-gl-pci with venus=on,blob=on,hostmem=...: parameters, the Venus capset, a context, host
// and guest blobs mapped and written, empty command streams with fences on two rings, sync objects, the latency of a
// submit + wait, and what a careless or hostile client gets (bad handles, bad sizes, a client that dies holding
// everything). Prints one line per check and "anvgpu-test: PASS" at the end. MIT.
//   build: clang -target x86_64-apple-macos13 -isysroot SDK -fuse-ld=lld -I../kext/AnathemaFB anvgpu-test.c \
//          -framework IOKit -framework CoreFoundation -o anvgpu-test
#include "AnathemaVirtGPU.h"
#include <mach/mach_time.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/wait.h>
#include <unistd.h>

static int fails;
#define CHECK(c, ...) do { int ok_ = !!(c); printf("%s ", ok_ ? "ok  " : "FAIL"); printf(__VA_ARGS__); printf("\n"); if (!ok_) fails++; } while (0)

static double ms(uint64_t t)
{
	static mach_timebase_info_data_t tb;
	if (!tb.denom) mach_timebase_info(&tb);
	return (double)t * tb.numer / tb.denom / 1e6;
}

struct venus_capset {   // the leading fields of virglrenderer's virgl_renderer_capset_venus
	uint32_t wire_format_version, vk_xml_version, vk_ext_command_serialization_spec_version,
	    vk_mesa_venus_protocol_spec_version, supports_blob_id_0;
	uint32_t vk_extension_mask1[32];
	uint32_t allow_vk_wait_syncs, supports_multiple_timelines, use_guest_vram;
};

static int child(void)
{
	// opens everything and dies without closing: the kernel must clean up after it
	io_connect_t c;
	if (anvgpu_open(&c)) return 1;
	struct anvgpu_ctx_param p[2] = {{ANVGPU_CTX_CAPSET_ID, ANVGPU_CAPSET_VENUS}, {ANVGPU_CTX_NUM_RINGS, 64}};
	if (anvgpu_context_init(c, p, 2)) return 2;
	for (int i = 0; i < 16; i++) {
		struct anvgpu_create_blob b = {ANVGPU_BLOB_MEM_HOST3D, ANVGPU_BLOB_FLAG_MAPPABLE, 1 << 20, 0, 0, 0, 0};
		struct anvgpu_create_blob_out o;
		if (anvgpu_create_blob(c, &b, &o)) return 3;
		uint64_t sz;
		char *m = anvgpu_map(c, o.handle, &sz);
		if (!m) return 4;
		m[0] = 1;
	}
	uint32_t s;
	anvgpu_sync_create(c, 0, &s);
	struct anvgpu_sync_point sp = {s, 0, 1};
	struct anvgpu_execbuffer e = {ANVGPU_EXEC_RING_IDX, 0, 0, 0, 0, 0, 1, 0, (uint64_t)(uintptr_t)&sp};
	anvgpu_execbuffer(c, &e, NULL);
	kill(getpid(), SIGKILL);
	return 0;
}

int main(int argc, char **argv)
{
	io_connect_t c;
	kern_return_t kr = anvgpu_open(&c);
	CHECK(kr == 0, "open %s (0x%x)", ANVGPU_SERVICE, kr);
	if (kr) { printf("anvgpu-test: FAIL\n"); return 1; }
	printf("     params: abi %llu, 3d %llu, blob %llu, host-visible %llu (%llu MiB), context-init %llu, capsets 0x%llx, irq %llu\n",
	       anvgpu_getparam(c, ANVGPU_PARAM_ABI), anvgpu_getparam(c, ANVGPU_PARAM_3D_FEATURES),
	       anvgpu_getparam(c, ANVGPU_PARAM_RESOURCE_BLOB), anvgpu_getparam(c, ANVGPU_PARAM_HOST_VISIBLE),
	       anvgpu_getparam(c, ANVGPU_PARAM_HOSTMEM_SIZE) >> 20, anvgpu_getparam(c, ANVGPU_PARAM_CONTEXT_INIT),
	       anvgpu_getparam(c, ANVGPU_PARAM_SUPPORTED_CAPSET_IDS), anvgpu_getparam(c, ANVGPU_PARAM_IRQ_MODE));
	CHECK(anvgpu_getparam(c, ANVGPU_PARAM_3D_FEATURES) && anvgpu_getparam(c, ANVGPU_PARAM_CONTEXT_INIT) &&
	      anvgpu_getparam(c, ANVGPU_PARAM_RESOURCE_BLOB) && anvgpu_getparam(c, ANVGPU_PARAM_HOST_VISIBLE),
	      "3d, context init, blobs and a host-visible region");
	CHECK(anvgpu_getparam(c, ANVGPU_PARAM_SUPPORTED_CAPSET_IDS) & (1u << ANVGPU_CAPSET_VENUS), "the Venus capset is offered");

	struct venus_capset vc = {0};
	kr = anvgpu_get_caps(c, ANVGPU_CAPSET_VENUS, 0, &vc, sizeof vc);
	CHECK(kr == 0 && vc.wire_format_version, "venus capset: wire format %u, vk.xml %u.%u.%u, protocol %u, blob id 0 %u, "
	      "wait syncs %u, multiple timelines %u (0x%x)", vc.wire_format_version, vc.vk_xml_version >> 22,
	      (vc.vk_xml_version >> 12) & 0x3ff, vc.vk_xml_version & 0xfff, vc.vk_mesa_venus_protocol_spec_version,
	      vc.supports_blob_id_0, vc.allow_vk_wait_syncs, vc.supports_multiple_timelines, kr);
	CHECK(anvgpu_get_caps(c, 99, 0, &vc, sizeof vc) != 0, "an unknown capset is refused");

	// before a context: what needs one is refused
	struct anvgpu_create_blob hb = {ANVGPU_BLOB_MEM_HOST3D, ANVGPU_BLOB_FLAG_MAPPABLE, 65536, 0, 0, 0, 0};
	struct anvgpu_create_blob_out ho;
	CHECK(anvgpu_create_blob(c, &hb, &ho) != 0, "a host blob without a context is refused");

	struct anvgpu_ctx_param bad[1] = {{ANVGPU_CTX_NUM_RINGS, 65}};
	CHECK(anvgpu_context_init(c, bad, 1) != 0, "65 rings are refused");
	struct anvgpu_ctx_param p[3] = {{ANVGPU_CTX_CAPSET_ID, ANVGPU_CAPSET_VENUS}, {ANVGPU_CTX_NUM_RINGS, 64},
	                                {ANVGPU_CTX_POLL_RINGS_MASK, 0}};
	kr = anvgpu_context_init(c, p, 3);
	CHECK(kr == 0, "venus context with 64 rings (0x%x)", kr);
	CHECK(anvgpu_context_init(c, p, 3) != 0, "a second context on the same connection is refused");

	// a host blob (what Venus' shmem is: HOST3D, mappable, blob id 0), mapped and written
	kr = anvgpu_create_blob(c, &hb, &ho);
	CHECK(kr == 0 && ho.handle && ho.res_id, "host blob: handle %u, resource %u (0x%x)", ho.handle, ho.res_id, kr);
	uint64_t hsz = 0;
	volatile uint32_t *hm = anvgpu_map(c, ho.handle, &hsz);
	CHECK(hm && hsz == 65536, "host blob mapped at %p, %llu bytes", (void *)hm, hsz);
	if (hm) {
		for (uint32_t i = 0; i < 16384; i++) hm[i] = i * 2654435761u;
		uint32_t bad_ = 0;
		for (uint32_t i = 0; i < 16384; i++) bad_ += hm[i] != i * 2654435761u;
		CHECK(bad_ == 0, "host blob reads back what was written (%u wrong)", bad_);
		CHECK(anvgpu_map(c, ho.handle, NULL) == (void *)hm, "mapping again gives the same address");
	}
	uint32_t rid = 0, bm = 0, bf = 0;
	uint64_t rsz = 0;
	CHECK(anvgpu_resource_info(c, ho.handle, &rid, &rsz, &bm, &bf) == 0 && rid == ho.res_id && rsz == 65536 &&
	      bm == ANVGPU_BLOB_MEM_HOST3D, "resource info: id %u size %llu mem %u flags %u", rid, rsz, bm, bf);

	// a guest blob
	struct anvgpu_create_blob gb = {ANVGPU_BLOB_MEM_GUEST, ANVGPU_BLOB_FLAG_MAPPABLE, 3 * 65536, 0, 0, 0, 0};
	struct anvgpu_create_blob_out go;
	kr = anvgpu_create_blob(c, &gb, &go);
	CHECK(kr == 0, "guest blob: handle %u, resource %u (0x%x)", go.handle, go.res_id, kr);
	uint64_t gsz = 0;
	volatile uint8_t *gm = kr ? NULL : anvgpu_map(c, go.handle, &gsz);
	CHECK(gm && gsz == 3 * 65536, "guest blob mapped, %llu bytes", gsz);
	if (gm) { gm[0] = 1; gm[gsz - 1] = 2; }

	// bigger host blobs, all mapped, then freed: the host-visible region's holes merge again
	uint32_t big[8];
	int bigok = 1;
	for (int i = 0; i < 8; i++) {
		struct anvgpu_create_blob b = {ANVGPU_BLOB_MEM_HOST3D, ANVGPU_BLOB_FLAG_MAPPABLE, 64 << 20, 0, 0, 0, 0};
		struct anvgpu_create_blob_out o;
		if (anvgpu_create_blob(c, &b, &o)) { bigok = 0; break; }
		big[i] = o.handle;
		volatile uint8_t *m = anvgpu_map(c, o.handle, NULL);
		if (!m) { bigok = 0; break; }
		m[0] = (uint8_t)i;
		m[(64 << 20) - 1] = (uint8_t)i;
	}
	for (int i = 0; i < 8 && bigok; i++) anvgpu_resource_destroy(c, big[i]);
	CHECK(bigok, "eight 64 MiB host blobs made, mapped, touched and destroyed");
	// a connection's host blobs are capped in all (16 GiB): a single 17 GiB one is refused before the host sees it
	{
		struct anvgpu_create_blob b = {ANVGPU_BLOB_MEM_HOST3D, 0, 17ull << 30, 0, 0, 0, 0};
		struct anvgpu_create_blob_out o;
		kr = anvgpu_create_blob(c, &b, &o);
		CHECK(kr == kIOReturnNoResources, "a 17 GiB host blob is over the connection's cap (0x%x)", kr);
	}
	// only root, WindowServer's user and the console user may open the user client: not nobody
	{
		pid_t p = fork();
		if (p == 0) {
			io_connect_t n = 0;
			if (setgid(4294967294u) || setuid(4294967294u)) _exit(2);
			_exit(anvgpu_open(&n) == 0 ? 1 : 0);
		}
		int st = 0;
		waitpid(p, &st, 0);
		CHECK(WIFEXITED(st) && WEXITSTATUS(st) == 0, "a process of user nobody cannot open the user client (exit %d)",
		      WIFEXITED(st) ? WEXITSTATUS(st) : -1);
	}

	// fences: empty command streams on ring 0, Venus' CPU timeline (a ring above 0 needs a VkQueue bound to it on the
	// host, which only a Venus command stream makes; a fence on an unbound ring makes the host drop the context:
	// anvgpu-ring-test)
	uint32_t s0 = 0, s1 = 0;
	CHECK(anvgpu_sync_create(c, 0, &s0) == 0 && anvgpu_sync_create(c, 5, &s1) == 0, "sync objects %u, %u", s0, s1);
	uint64_t v[2];
	CHECK(anvgpu_sync_query(c, (uint32_t[]){s0, s1}, v, 2) == 0 && v[0] == 0 && v[1] == 5, "initial values 0, 5");
	struct anvgpu_sync_point sp0 = {s0, 0, 1};
	struct anvgpu_execbuffer e = {ANVGPU_EXEC_RING_IDX, 0, 0, 0, 1, (uint64_t)(uintptr_t)&ho.handle, 1, 0,
	                              (uint64_t)(uintptr_t)&sp0};
	uint64_t fence = 0, t0 = mach_absolute_time();
	kr = anvgpu_execbuffer(c, &e, &fence);
	CHECK(kr == 0 && fence, "empty submit with a fence on ring 0: fence %llu (0x%x)", fence, kr);
	uint32_t first = 9;
	kr = anvgpu_sync_wait(c, &sp0, 1, 1, 2000000000ull, &first);
	uint64_t t1 = mach_absolute_time();
	CHECK(kr == 0, "its fence came back: sync 1 after %.3f ms (0x%x)", ms(t1 - t0), kr);
	CHECK(anvgpu_wait(c, ho.handle, ANVGPU_WAIT_NOWAIT) == 0, "the blob it named is idle again");
	struct anvgpu_sync_point sp1 = {s1, 0, 7};
	e.ring_idx = 0;
	e.num_bos = 0;
	e.out_syncs = (uint64_t)(uintptr_t)&sp1;
	kr = anvgpu_execbuffer(c, &e, &fence);
	kr |= anvgpu_sync_wait(c, &sp1, 1, 1, 2000000000ull, NULL);
	CHECK(kr == 0, "a second fence: sync goes 5 -> 7 (fence %llu)", fence);

	// latency: submit + wait, one at a time
	uint64_t n = 2000, ta = mach_absolute_time();
	for (uint64_t i = 2; i < n + 2; i++) {
		struct anvgpu_sync_point sp = {s0, 0, i};
		e.ring_idx = 0;
		e.out_syncs = (uint64_t)(uintptr_t)&sp;
		if (anvgpu_execbuffer(c, &e, NULL) || anvgpu_sync_wait(c, &sp, 1, 1, 2000000000ull, NULL)) { n = i; break; }
	}
	uint64_t tb = mach_absolute_time();
	CHECK(n == 2000, "%llu empty submits, each waited for: %.4f ms each", n, ms(tb - ta) / n);
	// many in flight, then one wait for the last
	ta = mach_absolute_time();
	for (uint64_t i = 0; i < 1000; i++) {
		struct anvgpu_sync_point sp = {s1, 0, 8 + i};
		e.ring_idx = 0;
		e.out_syncs = (uint64_t)(uintptr_t)&sp;
		if (anvgpu_execbuffer(c, &e, NULL)) break;
	}
	struct anvgpu_sync_point last = {s1, 0, 1007};
	kr = anvgpu_sync_wait(c, &last, 1, 1, 5000000000ull, NULL);
	tb = mach_absolute_time();
	CHECK(kr == 0, "1000 submits in flight, then one wait: %.4f ms each", ms(tb - ta) / 1000);

	// waits: any/all, timeout, CPU signal
	struct anvgpu_sync_point two[2] = {{s0, 0, 1}, {s1, 0, 1u << 30}};
	CHECK(anvgpu_sync_wait(c, two, 2, 0, 0, &first) == 0 && first == 0, "wait for any: the first one is done");
	t0 = mach_absolute_time();
	kr = anvgpu_sync_wait(c, two, 2, 1, 20000000ull, NULL);
	t1 = mach_absolute_time();
	CHECK(kr == kIOReturnTimeout && ms(t1 - t0) >= 19, "wait for all times out after %.1f ms (0x%x)", ms(t1 - t0), kr);
	CHECK(anvgpu_sync_signal(c, &two[1], 1) == 0 && anvgpu_sync_wait(c, two, 2, 1, 0, NULL) == 0, "signalled from the CPU");
	CHECK(anvgpu_sync_reset(c, &s1, 1) == 0 && anvgpu_sync_query(c, &s1, v, 1) == 0 && v[0] == 0, "reset to 0");

	// a careless client
	CHECK(anvgpu_map(c, 12345, NULL) == NULL, "map of an unknown handle is refused");
	CHECK(anvgpu_resource_destroy(c, 0) != 0 && anvgpu_resource_destroy(c, 0xffffffff) != 0, "destroy of handle 0 / ~0 refused");
	CHECK(anvgpu_sync_destroy(c, 777) != 0, "unknown sync refused");
	struct anvgpu_sync_point badsp = {9999, 0, 1};
	e.out_syncs = (uint64_t)(uintptr_t)&badsp;
	CHECK(anvgpu_execbuffer(c, &e, NULL) != 0, "submit naming an unknown sync is refused");
	e.out_syncs = (uint64_t)(uintptr_t)&sp0;
	e.ring_idx = 64;
	CHECK(anvgpu_execbuffer(c, &e, NULL) != 0, "ring 64 is refused");
	e.ring_idx = 0;
	e.cmd_size = 6;
	CHECK(anvgpu_execbuffer(c, &e, NULL) != 0, "a command stream that is not whole dwords is refused");
	e.cmd_size = 4096;
	e.cmd = 0x10;
	CHECK(anvgpu_execbuffer(c, &e, NULL) != 0, "a command stream at a bad address is refused");
	e.cmd_size = ANVGPU_EXEC_MAX_CMD + 4;
	CHECK(anvgpu_execbuffer(c, &e, NULL) != 0, "a command stream over 256 KiB is refused");
	e.cmd = 0;
	e.cmd_size = 0;
	e.num_bos = 1;
	e.bos = (uint64_t)(uintptr_t)(uint32_t[]){4242};
	CHECK(anvgpu_execbuffer(c, &e, NULL) != 0, "a submit naming an unknown blob is refused");
	struct anvgpu_create_blob huge = {ANVGPU_BLOB_MEM_GUEST, ANVGPU_BLOB_FLAG_MAPPABLE, 1ull << 40, 0, 0, 0, 0};
	CHECK(anvgpu_create_blob(c, &huge, &go) != 0, "a 1 TiB guest blob is refused");
	struct anvgpu_create_blob nomap = {ANVGPU_BLOB_MEM_HOST3D, 0, 65536, 0, 0, 0, 0};
	struct anvgpu_create_blob_out no;
	if (anvgpu_create_blob(c, &nomap, &no) == 0) {
		CHECK(anvgpu_map(c, no.handle, NULL) == NULL, "a blob made without MAPPABLE cannot be mapped");
		anvgpu_resource_destroy(c, no.handle);
	}
	uint64_t junk[3] = {1, 2, 3};
	CHECK(IOConnectCallMethod(c, ANVGPU_GETPARAM, junk, 3, NULL, 0, NULL, NULL, NULL, NULL) != 0, "wrong argument counts refused");
	CHECK(IOConnectCallMethod(c, 200, NULL, 0, NULL, 0, NULL, NULL, NULL, NULL) != 0, "an unknown selector is refused");

	CHECK(anvgpu_resource_destroy(c, ho.handle) == 0, "host blob destroyed (its mapping goes with it)");
	CHECK(anvgpu_map(c, ho.handle, NULL) == NULL, "its handle is gone");

	// a client that dies holding a context, 16 mapped blobs and a fence; then a new one gets everything again
	for (int round = 0; round < 3; round++) {
		pid_t pid = fork();
		if (!pid) _exit(child());
		int st = 0;
		waitpid(pid, &st, 0);
		CHECK(WIFSIGNALED(st) && WTERMSIG(st) == SIGKILL, "round %d: a client killed while holding everything", round);
	}
	io_connect_t c2;
	kr = anvgpu_open(&c2);
	kr |= anvgpu_context_init(c2, p, 3);
	struct anvgpu_create_blob b2 = {ANVGPU_BLOB_MEM_HOST3D, ANVGPU_BLOB_FLAG_MAPPABLE, 512ull << 20, 0, 0, 0, 0};
	kr |= anvgpu_create_blob(c2, &b2, &ho);
	CHECK(kr == 0 && anvgpu_map(c2, ho.handle, NULL), "after them: a new client maps a 512 MiB blob (0x%x)", kr);
	IOServiceClose(c2);

	printf("     fences completed on this connection: %llu, device interrupts so far: %llu\n",
	       anvgpu_getparam(c, ANVGPU_PARAM_FENCES_DONE), anvgpu_getparam(c, ANVGPU_PARAM_INTERRUPTS));
	IOServiceClose(c);
	printf("anvgpu-test: %s (%d failed)\n", fails ? "FAIL" : "PASS", fails);
	return fails != 0;
}
