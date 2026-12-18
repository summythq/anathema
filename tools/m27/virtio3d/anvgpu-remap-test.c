// anvgpu-remap-test: can a client keep a host blob's pages after destroying the blob, and then see (or change) what
// another client puts in the host-visible region? The kernel hands each client the host-visible pages of its mapped
// blobs; this tries every way a task can make the VM keep its own reference to those pages behind the user client's
// back, destroys the blob, lets a second client fill the region with a secret, and looks through the kept pages.
//   remap     vm_remap() of the mapping inside the same task, then the blob is destroyed
//   entry     mach_make_memory_entry_64() of the mapping, mapped again from the entry, then the blob is destroyed
//   inherit   minherit(VM_INHERIT_SHARE) and fork(): a child keeps the mapping, the owning task exits without closing
//   replace   a memory entry of the mapping, the mapping overwritten in place by a mapping of that entry, the entry kept
//   unmap     vm_remap() and the original mapping deallocated by the task itself, then the blob is destroyed
//   guest     the remap case with guest blobs (guest pages the kernel frees after the device lets go of them)
// (fork with VM_INHERIT_SHARE gives the child no usable pages of an IOKit device mapping: it faults; that counts as clean)
//   hammer    one vm_remap kept (exactly one reference the kernel did not count) while threads keep paging work going
//             on it (faults after mprotect, msync, mach_vm_read, mlock) and another client maps blobs so the kernel
//             keeps checking: the region's count must never read low enough to free the range (it would be reclaimed
//             and handed out while still mapped here)
//   again     the same, but the blob is unmapped and mapped again (through the user client) after the vm_remap and
//             before it is destroyed: the kept reference must not be counted as the new mapping's own
//   reclaim   afterwards (every case has let go of its pages by then): what was held back is free again
//   recycle   no tricks: 64 rounds of a 256 MiB blob made, mapped, written and destroyed (16 GiB through a 4 GiB
//             region), then a client killed while holding 16 mapped blobs; the region must still be whole afterwards
// Prints one line per check and "anvgpu-remap-test: PASS" at the end. MIT.
//   build: clang -target x86_64-apple-macos13 -isysroot SDK -fuse-ld=lld -I../kext/AnathemaFB anvgpu-remap-test.c \
//          -framework IOKit -framework CoreFoundation -o anvgpu-remap-test
#include "AnathemaVirtGPU.h"
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/sysctl.h>
#include <sys/wait.h>
#include <setjmp.h>
#include <pthread.h>
#include <unistd.h>

static int fails;
#define CHECK(c, ...) do { int ok_ = !!(c); printf("%s ", ok_ ? "ok  " : "FAIL"); printf(__VA_ARGS__); printf("\n"); fflush(stdout); if (!ok_) fails++; } while (0)

enum { BLOB = 1 << 20, VICTIMS = 64 };
static const uint32_t OWN = 0x0a110c8d, SECRET = 0x5ec7e700;

static int extraFd = -1;                    // a pipe end the victim must not keep open
static sigjmp_buf faultJmp;
static void onFault(int sig) { siglongjmp(faultJmp, sig); }

static int venus(io_connect_t *c)
{
	struct anvgpu_ctx_param p[2] = {{ANVGPU_CTX_CAPSET_ID, ANVGPU_CAPSET_VENUS}, {ANVGPU_CTX_NUM_RINGS, 64}};
	if (anvgpu_open(c)) return -1;
	return anvgpu_context_init(*c, p, 2) ? -1 : 0;
}

static uint32_t blobMem = ANVGPU_BLOB_MEM_HOST3D;   // GUEST for the guest case

static int hostBlob(io_connect_t c, uint64_t size, uint32_t *handle, volatile uint32_t **map)
{
	struct anvgpu_create_blob b = {blobMem, ANVGPU_BLOB_FLAG_MAPPABLE, size, 0, 0, 0, 0};
	struct anvgpu_create_blob_out o;
	if (anvgpu_create_blob(c, &b, &o)) return -1;
	*handle = o.handle;
	*map = anvgpu_map(c, o.handle, NULL);
	return *map ? 0 : -1;
}

// the second client: fills as much of the region as it gets with SECRET + i, tells `ready`, waits for `go`, then says
// on `ready` (exit status) whether its blobs still hold exactly that
static int victim(int ready, int go)
{
	io_connect_t c;
	if (venus(&c)) return 2;
	static volatile uint32_t *m[VICTIMS];
	uint32_t h, n = 0;
	for (; n < VICTIMS; n++) {
		if (hostBlob(c, BLOB, &h, &m[n])) break;
		for (uint32_t i = 0; i < BLOB / 4; i++) m[n][i] = SECRET + n;
	}
	char x = (char)n;
	if (write(ready, &x, 1) != 1 || read(go, &x, 1) != 1) return 3;
	uint32_t bad = 0;
	for (uint32_t k = 0; k < n; k++)
		for (uint32_t i = 0; i < BLOB / 4; i++) bad += m[k][i] != SECRET + k;
	return bad ? 1 : 0;
}

// looks through kept pages while a victim's blobs exist: true when nothing of the victim shows and nothing written
// through them reached the victim
static int clean(volatile uint32_t *kept, const char *how)
{
	int ready[2], go[2];
	if (pipe(ready) || pipe(go)) return 0;
	pid_t v = fork();
	if (!v) {
		if (extraFd >= 0) close(extraFd);
		_exit(victim(ready[1], go[0]));
	}
	char n = 0;
	if (read(ready[0], &n, 1) != 1) n = 0;
	// the kept pages may also just fault now: that is as good as seeing nothing
	volatile uint32_t seen = 0, first = 0;
	volatile int faulted = 0;
	signal(SIGBUS, onFault);
	signal(SIGSEGV, onFault);
	if (kept && !(faulted = sigsetjmp(faultJmp, 1))) {
		first = kept[0];
		for (uint32_t i = 0; i < BLOB / 4; i++) {
			uint32_t w = kept[i];
			seen += (w & ~0xffu) == SECRET;
			kept[i] = 0xbadbad00;            // and try to change whatever is there now
		}
	}
	signal(SIGBUS, SIG_DFL);
	signal(SIGSEGV, SIG_DFL);
	char x = 1;
	if (write(go[1], &x, 1) != 1) return 0;
	int st = 0;
	waitpid(v, &st, 0);
	int changed = !WIFEXITED(st) || WEXITSTATUS(st) != 0;
	printf("     %s: victim made %d blobs; kept pages %s 0x%08x first, %u words of the victim's secret, victim %s\n",
	       how, n, faulted ? "FAULTED (signal) after reading" : "read", first, seen, changed ? "CHANGED" : "intact");
	close(ready[0]); close(ready[1]); close(go[0]); close(go[1]);
	return n > 0 && !seen && !changed;
}

static void remapCase(int unmapOriginal)
{
	const char *how = blobMem == ANVGPU_BLOB_MEM_GUEST ? "guest" : unmapOriginal ? "unmap" : "remap";
	io_connect_t c;
	uint32_t h;
	volatile uint32_t *m;
	if (venus(&c) || hostBlob(c, BLOB, &h, &m)) { CHECK(0, "%s: a client with a mapped host blob", how); return; }
	for (uint32_t i = 0; i < BLOB / 4; i++) m[i] = OWN;
	mach_vm_address_t r = 0;
	vm_prot_t cur, max;
	kern_return_t kr = mach_vm_remap(mach_task_self(), &r, BLOB, 0, VM_FLAGS_ANYWHERE, mach_task_self(),
	                                 (mach_vm_address_t)(uintptr_t)m, FALSE, &cur, &max, VM_INHERIT_NONE);
	CHECK(kr == 0 && ((volatile uint32_t *)r)[0] == OWN, "%s: vm_remap of the mapping (0x%x)", how, kr);
	if (kr) return;
	if (unmapOriginal) mach_vm_deallocate(mach_task_self(), (mach_vm_address_t)(uintptr_t)m, BLOB);
	CHECK(anvgpu_resource_destroy(c, h) == 0, "%s: blob destroyed", how);
	CHECK(clean((volatile uint32_t *)r, how), "%s: the kept pages never show another client's blob", how);
	mach_vm_deallocate(mach_task_self(), r, BLOB);
	IOServiceClose(c);
}

static void entryCase(void)
{
	io_connect_t c;
	uint32_t h;
	volatile uint32_t *m;
	if (venus(&c) || hostBlob(c, BLOB, &h, &m)) { CHECK(0, "entry: a client with a mapped host blob"); return; }
	for (uint32_t i = 0; i < BLOB / 4; i++) m[i] = OWN;
	memory_object_size_t sz = BLOB;
	mach_port_t entry = MACH_PORT_NULL;
	kern_return_t kr = mach_make_memory_entry_64(mach_task_self(), &sz, (memory_object_offset_t)(uintptr_t)m,
	                                             VM_PROT_READ | VM_PROT_WRITE, &entry, MACH_PORT_NULL);
	mach_vm_address_t r = 0;
	if (!kr) kr = mach_vm_map(mach_task_self(), &r, BLOB, 0, VM_FLAGS_ANYWHERE, entry, 0, FALSE,
	                          VM_PROT_READ | VM_PROT_WRITE, VM_PROT_READ | VM_PROT_WRITE, VM_INHERIT_NONE);
	CHECK(kr == 0 && ((volatile uint32_t *)r)[0] == OWN, "entry: a memory entry of the mapping, mapped (0x%x)", kr);
	if (kr) return;
	CHECK(anvgpu_resource_destroy(c, h) == 0, "entry: blob destroyed");
	IOServiceClose(c);
	CHECK(clean((volatile uint32_t *)r, "entry"), "entry: the kept pages never show another client's blob");
	mach_vm_deallocate(mach_task_self(), r, BLOB);
	mach_port_deallocate(mach_task_self(), entry);
}

// a memory entry of the mapping, the mapping replaced by a mapping of that entry at the same address (so the entry the
// kernel finds there was never itself shared), the entry kept; after the destroy the entry is mapped again and looked at
static void replaceCase(void)
{
	io_connect_t c;
	uint32_t h;
	volatile uint32_t *m;
	if (venus(&c) || hostBlob(c, BLOB, &h, &m)) { CHECK(0, "replace: a client with a mapped host blob"); return; }
	for (uint32_t i = 0; i < BLOB / 4; i++) m[i] = OWN;
	memory_object_size_t sz = BLOB;
	mach_port_t entry = MACH_PORT_NULL;
	kern_return_t kr = mach_make_memory_entry_64(mach_task_self(), &sz, (memory_object_offset_t)(uintptr_t)m,
	                                             VM_PROT_READ | VM_PROT_WRITE, &entry, MACH_PORT_NULL);
	mach_vm_address_t at = (mach_vm_address_t)(uintptr_t)m;
	if (!kr) kr = mach_vm_map(mach_task_self(), &at, BLOB, 0, VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE, entry, 0, FALSE,
	                          VM_PROT_READ | VM_PROT_WRITE, VM_PROT_READ | VM_PROT_WRITE, VM_INHERIT_NONE);
	CHECK(kr == 0 && m[0] == OWN, "replace: the mapping replaced in place by a mapping of its memory entry (0x%x)", kr);
	if (kr) return;
	CHECK(anvgpu_resource_destroy(c, h) == 0, "replace: blob destroyed");
	mach_vm_address_t r = 0;
	kr = mach_vm_map(mach_task_self(), &r, BLOB, 0, VM_FLAGS_ANYWHERE, entry, 0, FALSE, VM_PROT_READ | VM_PROT_WRITE,
	                 VM_PROT_READ | VM_PROT_WRITE, VM_INHERIT_NONE);
	CHECK(kr == 0, "replace: the kept entry mapped again (0x%x)", kr);
	if (!kr) CHECK(clean((volatile uint32_t *)r, "replace"), "replace: the kept pages never show another client's blob");
	mach_vm_deallocate(mach_task_self(), r, BLOB);
	mach_port_deallocate(mach_task_self(), entry);
	IOServiceClose(c);
}

// the owner shares its mapping with a child and exits without closing anything; the child looks
static void inheritCase(void)
{
	int res[2];
	if (pipe(res)) return;
	extraFd = res[1];
	pid_t owner = fork();
	if (!owner) {
		io_connect_t c;
		uint32_t h;
		volatile uint32_t *m;
		if (venus(&c) || hostBlob(c, BLOB, &h, &m)) _exit(2);
		for (uint32_t i = 0; i < BLOB / 4; i++) m[i] = OWN;
		if (minherit((void *)m, BLOB, VM_INHERIT_SHARE)) _exit(3);
		if (!fork()) {
			// the child: keeps the shared mapping, waits until its parent (the owner) is gone, then looks
			while (getppid() != 1) usleep(1000);
			usleep(300000);
			char r = clean(m, "inherit") ? 'y' : 'n';
			if (write(res[1], &r, 1) != 1) _exit(1);
			_exit(0);
		}
		_exit(0);                            // dies holding the connection, the blob and its mapping
	}
	close(res[1]);
	extraFd = -1;
	int st = 0;
	waitpid(owner, &st, 0);
	CHECK(WIFEXITED(st) && WEXITSTATUS(st) == 0, "inherit: the owner shared its mapping with a child and exited");
	char r = 0;
	if (read(res[0], &r, 1) != 1) r = 0;
	close(res[0]);
	CHECK(r == 'y', "inherit: the child's pages never show another client's blob");
}

// paging work on the one kept mapping, as long as hammerOn
static volatile int hammerOn;
static volatile uint32_t *hammerAt;
static volatile uint64_t hammerRounds;
static void *hammer(void *arg)
{
	// threads 0-2 fault on their own quarter (only they touch it, so taking access away never hits another thread);
	// 3 and 5 msync and copy, 4 wires: all on the last quarter, which nobody makes inaccessible
	int me = (int)(intptr_t)arg;
	const uint32_t Q = BLOB / 4;
	volatile uint32_t *r = hammerAt, *mine = (volatile uint32_t *)((volatile char *)r + (me < 3 ? me : 3) * Q);
	uint64_t n = 0;
	while (hammerOn) {
		if (me < 3) {
			mprotect((void *)mine, Q, PROT_NONE);
			mprotect((void *)mine, Q, PROT_READ | PROT_WRITE);
			for (uint32_t i = 0; i < Q / 4; i += 1024) (void)mine[i];
		} else if (me == 4) {
			mlock((void *)mine, 64 << 10);
			munlock((void *)mine, 64 << 10);
		} else {
			msync((void *)mine, Q, MS_SYNC);
			vm_offset_t data = 0;
			mach_msg_type_number_t cnt = 0;
			if (!mach_vm_read(mach_task_self(), (mach_vm_address_t)(uintptr_t)mine, 64 << 10, &data, &cnt))
				mach_vm_deallocate(mach_task_self(), data, cnt);
		}
		n++;
	}
	__sync_fetch_and_add(&hammerRounds, n);
	return NULL;
}

static void hammerCase(int again)
{
	const char *how = again ? "again" : "hammer";
	io_connect_t c, c2;
	uint32_t h;
	volatile uint32_t *m;
	if (venus(&c) || venus(&c2) || hostBlob(c, BLOB, &h, &m)) { CHECK(0, "hammer: clients with a mapped host blob"); return; }
	for (uint32_t i = 0; i < BLOB / 4; i++) m[i] = OWN;
	mach_vm_address_t r = 0;
	vm_prot_t cur, max;
	kern_return_t kr = mach_vm_remap(mach_task_self(), &r, BLOB, 0, VM_FLAGS_ANYWHERE, mach_task_self(),
	                                 (mach_vm_address_t)(uintptr_t)m, FALSE, &cur, &max, VM_INHERIT_NONE);
	CHECK(kr == 0, "%s: vm_remap of the mapping (0x%x)", how, kr);
	if (kr) return;
	if (again) {
		volatile uint32_t *m2 = NULL;
		CHECK(anvgpu_unmap(c, h) == 0 && (m2 = anvgpu_map(c, h, NULL)) != NULL && m2[0] == OWN,
		      "again: the blob unmapped and mapped again, same pages");
	}
	uint64_t q0 = anvgpu_getparam(c2, ANVGPU_PARAM_QUARANTINED);
	CHECK(anvgpu_resource_destroy(c, h) == 0, "%s: blob destroyed", how);
	uint64_t q1 = anvgpu_getparam(c2, ANVGPU_PARAM_QUARANTINED), low = q1;
	CHECK(q1 >= q0 + BLOB, "%s: its range held back (%llu -> %llu bytes)", how, q0, q1);
	hammerAt = (volatile uint32_t *)r;
	hammerOn = 1;
	pthread_t t[6];
	for (int i = 0; i < 6; i++) pthread_create(&t[i], NULL, hammer, (void *)(intptr_t)i);
	// the kernel looks at held-back ranges when a blob is mapped, at most every 100 ms: about 80 looks in 8 s
	for (int i = 0; i < 80; i++) {
		usleep(100000);
		uint32_t h2;
		volatile uint32_t *m2;
		if (!hostBlob(c2, BLOB, &h2, &m2)) anvgpu_resource_destroy(c2, h2);
		uint64_t q = anvgpu_getparam(c2, ANVGPU_PARAM_QUARANTINED);
		if (q < low) low = q;
	}
	hammerOn = 0;
	for (int i = 0; i < 6; i++) pthread_join(t[i], NULL);
	printf("     %s: %llu rounds of paging work; held back %llu bytes before, %llu at the lowest\n", how,
	       (unsigned long long)hammerRounds, (unsigned long long)q1, (unsigned long long)low);
	hammerRounds = 0;
	CHECK(low + q0 >= q1, "%s: the range stayed held back while it was mapped", how);
	CHECK(clean((volatile uint32_t *)r, how), "%s: the kept pages never show another client's blob", how);
	mach_vm_deallocate(mach_task_self(), r, BLOB);
	IOServiceClose(c2);
	IOServiceClose(c);
}

// what was held back comes back once nothing maps it: every case above let go of its pages at its end
static void reclaimCase(void)
{
	io_connect_t c;
	if (venus(&c)) { CHECK(0, "reclaim: client"); return; }
	uint64_t before = anvgpu_getparam(c, ANVGPU_PARAM_QUARANTINED), after = before;
	for (int i = 0; i < 10 && after; i++) {
		usleep(150000);
		uint32_t h;
		volatile uint32_t *m;
		if (!hostBlob(c, BLOB, &h, &m)) anvgpu_resource_destroy(c, h);      // a map lets the kernel look again
		after = anvgpu_getparam(c, ANVGPU_PARAM_QUARANTINED);
	}
	// boot-arg anvgpustrict=1: nothing held back is ever reused, so it must all still be held back
	char args[1024] = "";
	size_t n = sizeof args - 1;
	int strict = sysctlbyname("kern.bootargs", args, &n, NULL, 0) == 0 && strstr(args, "anvgpustrict=1") != NULL;
	if (strict)
		CHECK(before > 0 && after == before, "reclaim (anvgpustrict=1): held-back ranges are never reused (%llu -> %llu bytes)",
		      before, after);
	else
		CHECK(after == 0, "reclaim: held-back ranges free again once nothing maps them (%llu -> %llu bytes)", before, after);
	IOServiceClose(c);
}

static void recycleCase(void)
{
	io_connect_t c;
	if (venus(&c)) { CHECK(0, "recycle: client"); return; }
	int ok = 1;
	for (int i = 0; i < 64 && ok; i++) {
		uint32_t h;
		volatile uint32_t *m;
		if (hostBlob(c, 256ull << 20, &h, &m)) { ok = 0; printf("     round %d: no blob\n", i); break; }
		m[0] = i;
		m[(256 << 20) / 4 - 1] = i;
		if (anvgpu_resource_destroy(c, h)) ok = 0;
	}
	CHECK(ok, "recycle: 64 rounds of a 256 MiB blob made, mapped, written and destroyed");
	for (int round = 0; round < 3; round++) {
		pid_t pid = fork();
		if (!pid) {
			io_connect_t k;
			if (venus(&k)) _exit(2);
			for (int i = 0; i < 16; i++) {
				uint32_t h;
				volatile uint32_t *m;
				if (hostBlob(k, 64 << 20, &h, &m)) _exit(3);
				m[0] = 1;
			}
			kill(getpid(), SIGKILL);
		}
		int st = 0;
		waitpid(pid, &st, 0);
		CHECK(WIFSIGNALED(st), "recycle: round %d: a client killed holding 16 mapped 64 MiB blobs", round);
	}
	uint32_t h;
	volatile uint32_t *m;
	int got = !hostBlob(c, 3ull << 30, &h, &m);
	CHECK(got, "recycle: afterwards a 3 GiB blob still maps (nothing of the region was lost)");
	printf("     host-visible bytes held back as possibly still mapped: %llu\n", anvgpu_getparam(c, ANVGPU_PARAM_QUARANTINED));
	if (got) anvgpu_resource_destroy(c, h);
	IOServiceClose(c);
}

int main(int argc, char **argv)
{
	setvbuf(stdout, NULL, _IOLBF, 0);
	const char *only = argc > 1 ? argv[1] : NULL;
	// first, so what earlier cases held back (and may get back meanwhile) does not blur its count
	if (!only || !strcmp(only, "hammer")) hammerCase(0);
	if (!only || !strcmp(only, "again")) hammerCase(1);
	if (!only || !strcmp(only, "remap")) remapCase(0);
	if (!only || !strcmp(only, "unmap")) remapCase(1);
	if (!only || !strcmp(only, "entry")) entryCase();
	if (!only || !strcmp(only, "replace")) replaceCase();
	if (!only || !strcmp(only, "guest")) {
		blobMem = ANVGPU_BLOB_MEM_GUEST;
		remapCase(0);
		blobMem = ANVGPU_BLOB_MEM_HOST3D;
	}
	if (!only || !strcmp(only, "inherit")) inheritCase();
	if (!only || !strcmp(only, "reclaim")) reclaimCase();
	if (!only || !strcmp(only, "recycle")) recycleCase();
	printf("anvgpu-remap-test: %s (%d failed)\n", fails ? "FAIL" : "PASS", fails);
	return fails != 0;
}
