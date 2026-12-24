/* host test of the sandbox stand-in's answers to sandbox_check_bulk (call 21), run by check_xcp3.sh */
#include <assert.h>
#include <stdio.h>
#include <string.h>

static unsigned char reserve[0x2000], answers[5000], *writable_end = answers + sizeof answers;
static int copy_in(unsigned long from, void *to, unsigned long n) { return memcpy(to, (void *)from, n), 0; }
static int copy_out(const void *from, unsigned long to, unsigned long n)
{
	if ((unsigned char *)to + n > writable_end)
		return 14;
	return memcpy((void *)to, from, n), 0;
}
static int say(const char *f, ...) { return (void)f, 0; }
static void oid(void *o) { (void)o; }
static const char *names[4];
static int registered, naps, kext_after;
static int reg(void **conf, void *h, void *x)
{
	return (void)h, (void)x, names[registered++] = conf[0], 0;
}
/* the kext's side: writes its 0 after so many naps */
static void nap(unsigned ms)
{
	assert(ms == 10);
	if (++naps == kext_after)
		__atomic_store_n((int *)(reserve + 0x1880), 0, __ATOMIC_RELEASE);
}
#define LOAD_KEXT 0
#define KPRINTF say
#define MAC_POLICY_REGISTER reg
#define IOSLEEP nap
#define SBXBASE reserve
#define SYSCTL_REGISTER_OID oid
#define SYSCTL_HANDLE_STRING 0
#define SYSCTL_SECURITY_MAC_CHILDREN 0
#define COPYIN copy_in
#define COPYOUT copy_out
#define PROC_FIND 0
#define PROC_RELE 0
#define PROC_UNIQUEID 0
#define PROC_PID 0
#define PROC_TASK 0
#define IOTASK_GET_ENTITLEMENT 0
#define KFREE_EXT 0
#define KHEAP_DATA_PRIVATE 0
#define STRLEN 0
#include "loadkexts.c"

static int bulk(u64 count)
{
	u64 ids[1] = {0}, a[7] = {1, 1, (u64)"file-read-data", 0, count, (u64)ids, (u64)answers};
	memset(answers, 1, sizeof answers); /* what SpotlightIndex does: denied until told otherwise */
	return sbx_syscall(0, 21, (u64)a);
}

int main(void)
{
	/* the parts of the reserve that are in use do not leak into the answers */
	memset(reserve, 0xff, 0x1854);
	u64 counts[] = {0, 1, 1024, SBX_ZEROS_LEN, SBX_ZEROS_LEN + 1, 4999};
	for (int i = 0; i < 6; i++) {
		assert(bulk(counts[i]) == 0);
		for (u64 k = 0; k < sizeof answers; k++)
			assert(answers[k] == (k >= counts[i]));
	}
	writable_end = answers + 2000;
	assert(bulk(4999) == 14);
	/* the Quarantine stand-in refuses the audit token lookup: a 0 would say that it wrote a token */
	assert(sbx_syscall(0, 182, 0) == 22);
	assert(sbx_syscall(0, 4, 0) == 22 && sbx_syscall(0, 3, 0) == 0);
	/* launchd waits for the kext: until its 0, at most as long as the loader says, and not at all for a 0 */
	int box[][3] = {/* ms, kext after so many naps (0 = never), naps */ {0, 0, 0}, {30000, 7, 7}, {30000, 1, 1}, {200, 0, 20}, {5, 0, 0}};
	for (int i = 0; i < 5; i++) {
		memset(reserve, 0, sizeof reserve);
		*(int *)(reserve + 0x1880) = box[i][0];
		registered = naps = 0;
		kext_after = box[i][1];
		register_sandbox();
		assert(naps == box[i][2]);
		assert(registered == 2 && !strcmp(names[0], "Sandbox") && !strcmp(names[1], "Quarantine"));
		assert(*(int *)(reserve + 0x1880) < 0); /* the kext sees that nobody waits any more */
	}
	puts("loadkexts_test: ok");
	return 0;
}
