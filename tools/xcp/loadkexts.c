typedef unsigned long u64;

#ifndef LOAD_KEXT /* tools/xcp/loadkexts_test.c brings its own */
#define LOAD_KEXT 0xffffff800098cfe0ul
#define KPRINTF 0xffffff8000299620ul
#define MAC_POLICY_REGISTER 0xffffff8000ac25b0ul
#define SBXBASE 0xaabbccddeeff1122ul
#define SYSCTL_REGISTER_OID 0xffffff8000816c10ul
#define SYSCTL_HANDLE_STRING 0xffffff8000817470ul
#define SYSCTL_SECURITY_MAC_CHILDREN 0xffffff80011885c8ul
#define COPYIN 0xffffff80003f56c0ul
#define COPYOUT 0xffffff80003f5870ul
#define PROC_FIND 0xffffff80007f8330ul
#define PROC_RELE 0xffffff80007f85f0ul
#define PROC_UNIQUEID 0xffffff80007f7f20ul
#define PROC_PID 0xffffff80007f8d00ul
#define PROC_TASK 0xffffff80007faf20ul
#define IOTASK_GET_ENTITLEMENT 0xffffff8000a8ce30ul
#define KFREE_EXT 0xffffff8000284c20ul
#define KHEAP_DATA_PRIVATE 0xffffff8001188e00ul
#define STRLEN 0xffffff80003b5800ul
#define IOSLEEP 0xffffff80009dac60ul
#endif

typedef int (*load_t)(const char *, int, int, unsigned short, unsigned short, void *);
typedef int (*reg_t)(void *, void *, void *);

/* aligned(1): clang pads each string array to 16 bytes otherwise, which the 0x700 bytes cannot spare */
/* ids back to back, an empty one ends the list. the disk image driver (last) matches nothing by themselves here, and hdiutil or open cannot attach a .dmg without them. fskitd refuses to start without the LiveFS kext (lifs), and diskarbitrationd then blocks waiting for it */
static const char kextids[] __attribute__((section(".text"), aligned(1))) =
	"com.apple.filesystems.tmpfs\0"
	"com.apple.AppleFSCompression.AppleFSCompressionTypeZlib\0"
	"com.apple.AppleFSCompression.AppleFSCompressionTypeDataless\0"
	"com.apple.filesystems.lifs\0"
	"com.apple.driver.AppleDiskImages2\0";
static const char fmt[] __attribute__((section(".text"), aligned(1))) = "anx loadkext %s: %d\n";
static const char fmt3[] __attribute__((section(".text"), aligned(1))) = "sandbox: pid %d slot %d\n";
static const char nm[] __attribute__((section(".text"), aligned(1))) = "Sandbox";
static const char fn[] __attribute__((section(".text"), aligned(1))) = "Sandbox stand-in";
/* the policy names libquarantine and the entitlement checks look for */
static const char qn[] __attribute__((section(".text"), aligned(1))) = "Quarantine";
/* security.mac.sandbox.sentinel: libsandbox reads it to build extension tokens (cfprefsd exits 254 without it) */
static const char sn[] __attribute__((section(".text"), aligned(1))) = "sandbox";
static const char sen[] __attribute__((section(".text"), aligned(1))) = "sentinel";
static const char fmt_n[] __attribute__((section(".text"), aligned(1))) = "N";
static const char fmt_a[] __attribute__((section(".text"), aligned(1))) = "A";
/* a string entitlement, which IOTaskGetEntitlement reads through the AMFI stand-in's XML lookup (its boolean
 * IOTaskHasEntitlement answers yes to everything) and returns as a KHEAP_DATA_PRIVATE copy the caller frees */
static const char emb[] __attribute__((section(".text"), aligned(1))) = "com.apple.private.sandbox.profile:embedded";
static const char sentinel[] __attribute__((section(".text"), aligned(1))) = "anathema-sandbox-sentinel-0001";

/* sandbox_check(pid, NULL, ...) asks whether a process is sandboxed at all, and daemons exit when the answer to
 * "did my sandbox take effect?" is no. this table remembers who entered one through sandbox_init (calls 0 and 1):
 * 8-byte keys pid << 40 | low 40 bits of the unique id, which the kernel never reuses, so a recycled pid misses and
 * an exec (same proc, same unique id) keeps it, as the real sandbox does. it lives in the zeroed sandbox reserve,
 * after the sysctl nodes and before the Quarantine conf (conf+0x1800).
 * two ways the answer differs from a real sandbox:
 *  - "sandboxed" is only a record that sandbox_init was called: no profile is applied and every operation is still
 *    allowed, so a process that reads "sandboxed" is not confined (the same holds for every process; only the
 *    answer changed)
 *  - a fork child has a new unique id and is not recorded, so it reads as unsandboxed, where the real sandbox
 *    carries the parent's profile across fork; a child that checks itself and exits on "no" would stop here */
#define SBX_TAB 0xc00
#define SBX_SLOTS 384
/* the end of the reserve, behind the Quarantine conf: nothing writes there (in table entries, and its bytes) */
#define SBX_ZEROS ((0x1900 - SBX_TAB) / 8)
#define SBX_ZEROS_LEN 0x700
/* behind the Quarantine conf: an int, how many ms launchd may still wait for AnathemaAMFI's policies. the loader sets
 * it (patches.rs, QTN_MAILBOX_OFF), the kext stores 0 once they are registered */
#define QTN_MAILBOX 0x1880
#define UID_MASK ((1ul << 40) - 1)

__attribute__((noinline)) static u64 *sbx_table(void)
{
	unsigned char *volatile base = (unsigned char *)SBXBASE;
	return (u64 *)(base + SBX_TAB);
}

/* noinline here and below: the inlined copies push the blob past the loader's 0x700 bytes */
__attribute__((noinline)) static u64 key_of(void *p)
{
	u64 pid = (u64)((int (*)(void *))PROC_PID)(p);
	return pid << 40 | (((u64(*)(void *))PROC_UNIQUEID)(p) & UID_MASK);
}

/* the key of the process that has this pid now, 0 if none */
__attribute__((noinline)) static u64 live_key(int pid)
{
	void *p = ((void *(*)(int))PROC_FIND)(pid);
	if (!p)
		return 0;
	u64 k = key_of(p);
	((int (*)(void *))PROC_RELE)(p);
	return k;
}

/* the first pass takes a free slot; when the table is full the second takes one whose process has exited.
 * no lock: a slot only changes by compare-and-swap, so two CPUs never take the same one */
static void sbx_record(void *p)
{
	u64 *t = sbx_table(), k = key_of(p);
	int i;
	for (int pass = 0; pass < 2; pass++)
		for (i = 0; i < SBX_SLOTS; i++) {
			u64 old = t[i];
			if (old == k)
				return;
			if (old && (!pass || live_key((int)(old >> 40)) == old))
				continue;
			if (__sync_bool_compare_and_swap(&t[i], old, k))
				goto done;
		}
done: /* slot SBX_SLOTS: the table is full */
	((int (*)(const char *, ...))KPRINTF)(fmt3, (int)(k >> 40), i);
}

/* noinline, for the size: EFAULT when the caller can't write there */
__attribute__((noinline)) static int out(const void *from, u64 to, u64 len)
{
	return ((int (*)(const void *, u64, u64))COPYOUT)(from, to, len) ? 14 : 0;
}

/* libsandbox's __mac_syscall("Sandbox", call, arg): 0 applies a compiled profile, 1 a named builtin one, 2 is
 * sandbox_check, 4 the container path lookup by audit token, 5 and 6 issue and consume extensions. for call 2 arg
 * points at libsandbox's check request:
 * +0x00 where the answer goes (u64, nonzero = denied), +0x08 pid, +0x10 operation (NULL = is it sandboxed at all),
 * +0x18 filter type, +0x20 filter value, +0x28 flags (0x80000000: +0x30 is a unique id, 0x40000000: a pidversion).
 * libsandbox reads the answer only when the call returns 0. every operation stays allowed as before; only the
 * NULL-operation question about a recorded process now gets the true answer.
 * 21 is sandbox_check_bulk: +0x00 pid, +0x08 pid version, +0x10 operation, +0x18 filter type, +0x20 how many file ids,
 * +0x28 the ids, +0x30 the answers, one byte each (nonzero = denied). SpotlightIndex presets the answers to "denied",
 * so they have to be written: without that no Spotlight search found a file on a volume with permissions */
static int sbx_syscall(void *p, int call, u64 arg)
{
	if (call == 0 || call == 1) {
		sbx_record(p);
		return 0;
	}
	u64 a[7], one = 1;
	/* 182 is libquarantine's audit token lookup, asked of the Quarantine stand-in below: nothing here can answer it,
	 * and a 0 without a token made tccd take what was in its buffer for the responsible process */
	if (call == 4 || call == 182)
		return 22;
	/* calls 2, 5 and 21 pass 0x38 bytes, call 6 only 0x18: copy in no more than was passed */
	if ((call != 2 && call != 5 && call != 6 && call != 21) || ((int (*)(u64, void *, u64))COPYIN)(arg, a, call == 6 ? 0x18 : sizeof a))
		return 0;
	/* sharingd issues itself an extension for its mds cache, consumes it and gives up when the token is empty or the
	 * handle 0. call 5 (sandbox_extension_issue_*) gets a token in its buffer at +0x20 (the sentinel string serves);
	 * call 6 (sandbox_extension_consume: token, length, where the handle goes) gets handle 1. nothing is enforced,
	 * so the access an extension would grant is already there.
	 * the call 5 request has no length field: libsandbox (27.3) always passes a malloc(0x3ff0) buffer there, the
	 * size the real kext writes its much longer tokens into, and our token is 31 bytes. copyout only reaches the
	 * caller's own address space and fails on an address it can't write, which goes back as EFAULT (a NULL buffer
	 * as EINVAL) so libsandbox reports the failure instead of using a buffer we never filled */
	if (call == 5)
		return !a[4] ? 22 : out(sentinel, a[4], sizeof sentinel);
	if (call == 21) {
		int e = 0;
		a[4] = (unsigned)a[4]; /* an int in libsandbox: a raw syscall can't keep this loop busy for terabytes */
		for (u64 n; !e && (n = a[4]); a[4] -= n, a[6] += n) {
			if (n > SBX_ZEROS_LEN)
				n = SBX_ZEROS_LEN;
			e = out(sbx_table() + SBX_ZEROS, a[6], n);
		}
		return e;
	}
	if (call == 6)
		return !a[2] ? 22 : out(&one, a[2], 8);
	if (a[2])
		return 0;
	void *q = ((void *(*)(int))PROC_FIND)((int)a[1]);
	if (!q)
		return 0;
	u64 k = key_of(q), hit = 0, *t = sbx_table();
	if (!((a[5] & 0x80000000) && ((a[6] ^ k) & UID_MASK))) {
		for (int i = 0; i < SBX_SLOTS && !hit; i++)
			hit = t[i] == k;
		/* wifip2pd never enters one itself: the real kext sandboxes it at exec, from the profile its signature names */
		char *s = hit ? 0 : ((char *(*)(void *, const char *))IOTASK_GET_ENTITLEMENT)(((void *(*)(void *))PROC_TASK)(q), emb);
		if (s) {
			((void (*)(void *, void *, u64))KFREE_EXT)((void *)KHEAP_DATA_PRIVATE, s, ((u64(*)(const char *))STRLEN)(s) + 1);
			hit = 1;
		}
	}
	((int (*)(void *))PROC_RELE)(q);
	if (hit)
		out(&one, a[0], 8);
	return 0;
}

/* waits until *left, which says how many ms are left, has gone below 0. asm: the compiler writes the locked
 * subtraction longer, and twice */
static inline void wait_for_kext(int *left)
{
again:
	__asm__ goto("lock subl $10, %0\n js %l1" : : "m"(*left) : "memory", "cc" : over);
	((void (*)(unsigned))IOSLEEP)(10);
	goto again;
over:;
}

static void register_sandbox(void)
{
	/* volatile: keeps the compiler from folding SBXBASE + offset into new constants the loader cannot relocate */
	unsigned char *volatile base = (unsigned char *)SBXBASE;
	unsigned char *conf = base;
	unsigned char *ops = conf + 0x60;
	*(const char **)(conf + 0x0) = nm;
	*(const char **)(conf + 0x8) = fn;
	*(void **)(conf + 0x20) = ops;
	*(void **)(ops + 0x3a8) = (void *)sbx_syscall;
	int r = ((reg_t)MAC_POLICY_REGISTER)(conf, conf + 0x50, 0);
	((int (*)(const char *, ...))KPRINTF)(fmt, nm, r);
	/* AnathemaAMFI (quarantine.c) registers a Quarantine policy of its own, which answers libquarantine's audit token
	 * lookup. The first one to register keeps the name until the next start, and the kext's thread can be held up until
	 * now (mac_policy_register waits for every running hook): so launchd waits here until the kext has said that it is
	 * through. The loader sets how long, in ms: 0 when the collection has no kext that says so, or with anx_qtn_wait=0.
	 * the kext stores a 0 there; the subtraction is one locked instruction, so it can't undo that store */
	unsigned char *q = conf + 0x1800;
	wait_for_kext((int *)(q + QTN_MAILBOX - 0x1800));
	/* the stand-in shares the sandbox ops table. It gets EEXIST after the kext's; otherwise it answers instead (0 and
	 * nothing done), but refuses the token lookup, so tccd denies what it can't attribute */
	*(const char **)(q + 0x0) = qn;
	*(const char **)(q + 0x8) = fn + 8; /* "stand-in" */
	*(void **)(q + 0x20) = ops;
	((reg_t)MAC_POLICY_REGISTER)(q, q + 0x50, 0);
	/* sysctl node security.mac.sandbox and the string leaf sentinel (struct sysctl_oid, 0x50 bytes each). the empty
	 * asm hides that leaf is conf + 0xb60: the compiler then writes the short 8-bit offsets, 60 bytes less */
	unsigned char *leaf = conf + 0xb60;
	__asm__("" : "+r"(leaf));
	unsigned char *node = leaf - 0x60, *kids = leaf + 0x60;
	*(void **)(node + 0x00) = (void *)SYSCTL_SECURITY_MAC_CHILDREN;
	*(u64 *)(node + 0x10) = 0x80c00001ffffffffull;
	*(void **)(node + 0x18) = kids;
	*(const char **)(node + 0x28) = sn;
	*(const char **)(node + 0x38) = fmt_n;
	*(const char **)(node + 0x40) = sn;
	*(u64 *)(node + 0x48) = 1;
	*(void **)(leaf + 0x00) = kids;
	*(u64 *)(leaf + 0x10) = 0x80c00003ffffffffull;
	*(const char **)(leaf + 0x18) = sentinel;
	*(int *)(leaf + 0x20) = sizeof sentinel;
	*(const char **)(leaf + 0x28) = sen;
	*(void **)(leaf + 0x30) = (void *)SYSCTL_HANDLE_STRING;
	*(const char **)(leaf + 0x38) = fmt_a;
	*(const char **)(leaf + 0x40) = sen;
	*(u64 *)(leaf + 0x48) = 1;
	((void (*)(void *))SYSCTL_REGISTER_OID)(node);
	((void (*)(void *))SYSCTL_REGISTER_OID)(leaf);
}

/* noinline: four inlined copies do not fit */
__attribute__((noinline)) static void one(const char *id)
{
	int r = ((load_t)LOAD_KEXT)(id, 0, 0, 0, 2, 0);
	((int (*)(const char *, ...))KPRINTF)(fmt, id, r);
}

void anx_loadkexts(void)
{
	register_sandbox();
	for (const char *p = kextids; *p; p++) {
		one(p);
		while (*p)
			p++;
	}
}

__asm__(
	".section .anxcave,\"ax\"\n"
	".globl anx_cave3\n"
	"anx_cave3:\n"
	"push %rdi\n push %rsi\n push %rdx\n push %rcx\n push %r8\n push %r9\n"
	"sub $8,%rsp\n"
	"call anx_loadkexts\n"
	"add $8,%rsp\n"
	"pop %r9\n pop %r8\n pop %rcx\n pop %rdx\n pop %rsi\n pop %rdi\n"
	"push %rbp\n mov %rsp,%rbp\n push %r15\n"
	"jmp *1f(%rip)\n"
	"1: .quad 0xffffff80007e7bc6\n"
	".text\n");
