typedef unsigned long u64;

#define LOAD_KEXT 0xffffff800098cfe0ul
#define KPRINTF 0xffffff8000299620ul
#define MAC_POLICY_REGISTER 0xffffff8000ac25b0ul
#define SBXBASE 0xaabbccddeeff1122ul
#define SYSCTL_REGISTER_OID 0xffffff8000816c10ul
#define SYSCTL_HANDLE_STRING 0xffffff8000817470ul
#define SYSCTL_SECURITY_MAC_CHILDREN 0xffffff80011885c8ul
#define PROC_PID 0xffffff80007f8d00ul
#define IOTASK_GET_ENTITLEMENT 0xffffff8000a8ce30ul
#define KFREE_EXT 0xffffff8000284c20ul
#define KHEAP_DATA_PRIVATE 0xffffff8001188e00ul
#define STRLEN 0xffffff80003b5800ul

/* 27.3 (26C62, KDK 26C60) kernel functions the Quarantine responsibility answers use; a host test defines its own */
#ifndef COPYIN
#define COPYIN 0xffffff80003f56c0ul
#define COPYOUT 0xffffff80003f5870ul
#define COPYOUTSTR 0xffffff8000960550ul
#define PROC_FIND 0xffffff80007f8330ul
#define PROC_RELE 0xffffff80007f85f0ul
#define PROC_PIDVERSION 0xffffff80007f8d80ul
#define PROC_UNIQUEID 0xffffff80007f7f20ul
#define PROC_TASK 0xffffff80007faf20ul
#define TASK_GET_AUDIT_TOKEN 0xffffff80002c86d0ul
#define PROC_PIDPATHINFO_INTERNAL 0xffffff800089b6e0ul
#define CSPROC_GET_TEAMID 0xffffff80007bf760ul
#define CS_IDENTITY_GET 0xffffff80007c0240ul
#define CSPROC_GET_BLOB 0xffffff80007bf470ul
#define CSPROC_GET_PLATFORM_BINARY 0xffffff80007bf8d0ul
#define PROC_CSFLAGS 0xffffff80007fa110ul
#define PROC_PLATFORM 0xffffff80007fa2c0ul
#define PROC_SDK 0xffffff80007fa3e0ul
#endif

typedef int (*load_t)(const char *, int, int, unsigned short, unsigned short, void *);
typedef int (*reg_t)(void *, void *, void *);
typedef void *(*pfn_t)(void *);
typedef int (*ifn_t)(void *);
#define copyin(u, k, n) ((int (*)(u64, void *, u64))COPYIN)(u, k, n)
#define copyout(k, u, n) ((int (*)(const void *, u64, u64))COPYOUT)(k, u, n)

/* aligned(1): clang pads each string array to 16 bytes otherwise, which the 0x700 bytes cannot spare */
static const char k1[] __attribute__((section(".text"), aligned(1))) = "com.apple.filesystems.tmpfs";
static const char k2[] __attribute__((section(".text"), aligned(1))) = "com.apple.AppleFSCompression.AppleFSCompressionTypeZlib";
static const char k3[] __attribute__((section(".text"), aligned(1))) = "com.apple.AppleFSCompression.AppleFSCompressionTypeDataless";
/* fskitd refuses to start without the LiveFS kext, and diskarbitrationd then blocks waiting for it */
static const char k4[] __attribute__((section(".text"), aligned(1))) = "com.apple.filesystems.lifs";
static const char fmt[] __attribute__((section(".text"), aligned(1))) = "anx loadkext %s: %d\n";
static const char fmt2[] __attribute__((section(".text"), aligned(1))) = "anx sandbox stand-in registered: %d\n";
static const char fmt3[] __attribute__((section(".text"), aligned(1))) = "anx sandbox: pid %d entered, slot %d\n";
static const char nm[] __attribute__((section(".text"), aligned(1))) = "Sandbox";
static const char fn[] __attribute__((section(".text"), aligned(1))) = "Sandbox stand-in";
/* the policy names libquarantine and the entitlement checks look for */
static const char qn[] __attribute__((section(".text"), aligned(1))) = "Quarantine";
static const char qfn[] __attribute__((section(".text"), aligned(1))) = "Quarantine stand-in";
/* security.mac.sandbox.sentinel: libsandbox reads it to build extension tokens (cfprefsd exits 254 without it) */
static const char sn[] __attribute__((section(".text"), aligned(1))) = "sandbox";
static const char sen[] __attribute__((section(".text"), aligned(1))) = "sentinel";
static const char fmt_n[] __attribute__((section(".text"), aligned(1))) = "N";
static const char fmt_a[] __attribute__((section(".text"), aligned(1))) = "A";
/* a string entitlement, which IOTaskGetEntitlement reads through the AMFI stand-in's XML lookup (its boolean
 * IOTaskHasEntitlement answers yes to everything) and returns as a KHEAP_DATA_PRIVATE copy the caller frees */
static const char emb[] __attribute__((section(".text"), aligned(1))) = "com.apple.private.sandbox.profile:embedded";
static const char sentinel[] __attribute__((section(".text"), aligned(1))) = "anathema-sandbox-sentinel-0001";

__attribute__((noinline)) static int put(u64 uaddr, u64 v, u64 n)
{
	return uaddr ? copyout(&v, uaddr, n) : 0;
}

/* a[i] points at a u64 buffer size, a[i + 1] at the buffer; the size comes back as bytes written (0: none) */
static int str(const u64 *a, int i, const char *s)
{
	u64 cap = 0, done = 0;
	if (!a[i] || !a[i + 1] || copyin(a[i], &cap, 8) || !cap)
		return 0;
	int e = s ? ((int (*)(const char *, u64, u64, u64 *))COPYOUTSTR)(s, a[i + 1], cap, &done) : 0;
	return e ? e : put(a[i], done, 8);
}

/*
 * Quarantine 0xb4 (pid responsible for pid) and 0xb6 (responsible audit token and identity), argument layout from
 * libquarantine __qtn_syscall_responsibility_get2/get3 and the 27.3 Quarantine kext. Nothing tracks responsibility
 * without that kext, so each process is responsible for itself. Answering 0 without filling the buffers left tccd
 * with an uninitialized token ("Failed to create attribution chain"), so every TCC check failed.
 * 0xb6: a[0] pid, a[1] pidversion, a[2] audit token out, a[3]/a[4] path, a[6]/a[7] team id, a[8]/a[9] signing id,
 * a[11] platform binary, a[12]/a[13] entitlements xml, a[17] platform, a[18] sdk, a[19] csflags; 0xb4 uses a[0..4]
 * (a[1] pid out, a[2] unique id out, a[3]/a[4] path). Fields left out (uuid, fs ids) stay as the caller zeroed them.
 * shortcut: no same-uid or PRIV_GLOBAL_PROC_INFO check like the real kext, add one if untrusted callers matter.
 */
static int resp(int call, u64 uarg)
{
	u64 a[25];
	char path[1024];
	int r, e = copyin(uarg, a, call == 0xb4 ? 0x28 : 0xc8);
	if (e)
		return e;
	void *p = ((pfn_t)PROC_FIND)((void *)a[0]);
	if (!p)
		return 3;
	void *t = ((pfn_t)PROC_TASK)(p);
	if (call == 0xb4) {
		e = put(a[1], a[0], 8) ?: put(a[2], ((u64 (*)(void *))PROC_UNIQUEID)(p), 8);
	} else if (!t || (int)a[1] != ((ifn_t)PROC_PIDVERSION)(p)) {
		e = 3;
	} else {
		unsigned tok[8];
		((void (*)(void *, unsigned *))TASK_GET_AUDIT_TOKEN)(t, tok);
		u64 fl = 0;
		((int (*)(void *, u64 *))PROC_CSFLAGS)(p, &fl);
		e = (a[2] ? copyout(tok, a[2], 32) : 0) ?: str(a, 6, ((pfn_t)CSPROC_GET_TEAMID)(p)) ?:
			str(a, 8, ((pfn_t)CS_IDENTITY_GET)(p)) ?: put(a[11], ((ifn_t)CSPROC_GET_PLATFORM_BINARY)(p) != 0, 8) ?:
			put(a[17], ((ifn_t)PROC_PLATFORM)(p), 4) ?: put(a[18], ((ifn_t)PROC_SDK)(p), 4) ?: put(a[19], fl, 8);
		/* the entitlement xml unverified, like the amfi stand-in: cs_blob+0xc0 is a blob with an 8 byte header */
		unsigned char *b = ((pfn_t)CSPROC_GET_BLOB)(p);
		b = b ? *(unsigned char **)(b + 0xc0) : 0;
		u64 n = b ? __builtin_bswap32(*(unsigned *)(b + 4)) : 0, cap = 0;
		n = n > 8 ? n - 8 : 0;
		/* ERANGE with the needed size makes libquarantine retry with a larger buffer */
		if (!e && a[12] && a[13])
			e = copyin(a[12], &cap, 8) ?: put(a[12], n, 8) ?: (n > cap ? 34 : n ? copyout(b + 8, a[13], n) : 0);
	}
	if (!e)
		e = str(a, 3, ((int (*)(void *, u64, char *, unsigned, int *))PROC_PIDPATHINFO_INTERNAL)(p, 0, path, sizeof path, &r) ? 0 : path);
	((void (*)(void *))PROC_RELE)(p);
	return e;
}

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
#define UID_MASK ((1ul << 40) - 1)

static u64 *sbx_table(void)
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
	for (int pass = 0; pass < 2; pass++)
		for (int i = 0; i < SBX_SLOTS; i++) {
			u64 old = t[i];
			if (old == k)
				return;
			if (old && (!pass || live_key((int)(old >> 40)) == old))
				continue;
			if (__sync_bool_compare_and_swap(&t[i], old, k)) {
				((int (*)(const char *, ...))KPRINTF)(fmt3, (int)(k >> 40), i);
				return;
			}
		}
	((int (*)(const char *, ...))KPRINTF)(fmt3, (int)(k >> 40), -1);
}

/* libsandbox's __mac_syscall("Sandbox", call, arg): 0 applies a compiled profile, 1 a named builtin one, 2 is
 * sandbox_check, 4 the container path lookup by audit token, 5 and 6 issue and consume extensions. for call 2 arg
 * points at libsandbox's check request:
 * +0x00 where the answer goes (u64, nonzero = denied), +0x08 pid, +0x10 operation (NULL = is it sandboxed at all),
 * +0x18 filter type, +0x20 filter value, +0x28 flags (0x80000000: +0x30 is a unique id, 0x40000000: a pidversion).
 * libsandbox reads the answer only when the call returns 0. every operation stays allowed as before; only the
 * NULL-operation question about a recorded process now gets the true answer */
static int sbx_syscall(void *p, int call, u64 arg)
{
	if (call == 0xb4 || call == 0xb6)
		return resp(call, arg);
	if (call == 0 || call == 1) {
		sbx_record(p);
		return 0;
	}
	u64 a[7], one = 1;
	if (call == 4)
		return 22;
	/* calls 2 and 5 pass 0x38 bytes, call 6 only 0x18: copy in no more than was passed */
	if ((call != 2 && call != 5 && call != 6) || ((int (*)(u64, void *, u64))COPYIN)(arg, a, call == 6 ? 0x18 : sizeof a))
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
		return !a[4] ? 22 : ((int (*)(const void *, u64, u64))COPYOUT)(sentinel, a[4], sizeof sentinel) ? 14 : 0;
	if (call == 6)
		return !a[2] ? 22 : ((int (*)(const void *, u64, u64))COPYOUT)(&one, a[2], 8) ? 14 : 0;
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
		((int (*)(const void *, u64, u64))COPYOUT)(&one, a[0], 8);
	return 0;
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
	((int (*)(const char *, ...))KPRINTF)(fmt2, r);
	/* the Quarantine stand-in shares the sandbox ops table. AnathemaAMFI (quarantine.c) registers a Quarantine policy
	 * of its own long before this runs, which answers libquarantine's audit token lookup; this registration then gets
	 * EEXIST and only stands in on a collection without AnathemaAMFI */
	unsigned char *q = conf + 0x1800;
	*(const char **)(q + 0x0) = qn;
	*(const char **)(q + 0x8) = qfn;
	*(void **)(q + 0x20) = ops;
	((reg_t)MAC_POLICY_REGISTER)(q, q + 0x50, 0);
	/* sysctl node security.mac.sandbox and the string leaf sentinel (struct sysctl_oid, 0x50 bytes each) */
	unsigned char *node = conf + 0xb00, *leaf = conf + 0xb60, *kids = conf + 0xbc0;
	char *val = (char *)(conf + 0xbd0);
	for (int i = 0; i < 30; i++)
		val[i] = sentinel[i];
	val[30] = 0;
	*(void **)(kids) = 0;
	*(void **)(node + 0x00) = (void *)SYSCTL_SECURITY_MAC_CHILDREN;
	*(u64 *)(node + 0x10) = 0x80c00001ffffffffull;
	*(void **)(node + 0x18) = kids;
	*(const char **)(node + 0x28) = sn;
	*(const char **)(node + 0x38) = fmt_n;
	*(const char **)(node + 0x40) = sn;
	*(u64 *)(node + 0x48) = 1;
	*(void **)(leaf + 0x00) = kids;
	*(u64 *)(leaf + 0x10) = 0x80c00003ffffffffull;
	*(void **)(leaf + 0x18) = val;
	*(int *)(leaf + 0x20) = 0x1f;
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
	one(k1);
	one(k2);
	one(k3);
	one(k4);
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
