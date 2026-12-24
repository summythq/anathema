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
#define LOAD_KEXT 0
#define KPRINTF 0
#define MAC_POLICY_REGISTER 0
#define SBXBASE reserve
#define SYSCTL_REGISTER_OID 0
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
	puts("loadkexts_test: ok");
	return 0;
}
