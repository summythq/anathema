typedef unsigned long u64;

#define LOAD_KEXT 0xffffff800098d110ul
#define KPRINTF 0xffffff8000299770ul
#define MAC_POLICY_REGISTER 0xffffff8000ac26e0ul
#define SBXBASE 0xaabbccddeeff1122ul
#define SYSCTL_REGISTER_OID 0xffffff8000816d40ul
#define SYSCTL_HANDLE_STRING 0xffffff80008175a0ul
#define SYSCTL_SECURITY_MAC_CHILDREN 0xffffff80011885c8ul

typedef int (*load_t)(const char *, int, int, unsigned short, unsigned short, void *);
typedef int (*reg_t)(void *, void *, void *);

static const char k1[] __attribute__((section(".text"))) = "com.apple.filesystems.tmpfs";
static const char k2[] __attribute__((section(".text"))) = "com.apple.AppleFSCompression.AppleFSCompressionTypeZlib";
static const char k3[] __attribute__((section(".text"))) = "com.apple.AppleFSCompression.AppleFSCompressionTypeDataless";
/* fskitd refuses to start without the LiveFS kext, and diskarbitrationd then blocks waiting for it */
static const char k4[] __attribute__((section(".text"))) = "com.apple.filesystems.lifs";
static const char fmt[] __attribute__((section(".text"))) = "anx loadkext %s: %d\n";
static const char fmt2[] __attribute__((section(".text"))) = "anx sandbox stand-in registered: %d\n";
static const char nm[] __attribute__((section(".text"))) = "Sandbox";
static const char fn[] __attribute__((section(".text"))) = "Sandbox stand-in";
/* the policy names libquarantine and the entitlement checks look for */
static const char qn[] __attribute__((section(".text"))) = "Quarantine";
static const char qfn[] __attribute__((section(".text"))) = "Quarantine stand-in";
/* security.mac.sandbox.sentinel: libsandbox reads it to build extension tokens (cfprefsd exits 254 without it) */
static const char sn[] __attribute__((section(".text"))) = "sandbox";
static const char sen[] __attribute__((section(".text"))) = "sentinel";
static const char fmt_n[] __attribute__((section(".text"))) = "N";
static const char fmt_a[] __attribute__((section(".text"))) = "A";
static const char sentinel[] __attribute__((section(".text"))) = "anathema-sandbox-sentinel-0001";

static int sbx_syscall(void *p, int call, void *arg)
{
	(void)p;
	(void)arg;
	return call == 4 ? 22 : 0;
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
	/* the Quarantine stand-in shares the sandbox ops table */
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

static void one(const char *id)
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
	"1: .quad 0xffffff80007e7cf6\n"
	".text\n");
