typedef unsigned long u64;

#define LOAD_KEXT 0xffffff800098cfe0ul
#define KPRINTF 0xffffff8000299620ul

typedef int (*load_t)(const char *, int, int, unsigned short, unsigned short, void *);

/* aligned(1): clang pads each string array to 16 bytes otherwise, which the 0x700 bytes cannot spare */
/* ids back to back, an empty one ends the list. the disk image driver (last) matches nothing by themselves here, and hdiutil or open cannot attach a .dmg without them. fskitd refuses to start without the LiveFS kext (lifs), and diskarbitrationd then blocks waiting for it */
static const char kextids[] __attribute__((section(".text"), aligned(1))) =
	"com.apple.filesystems.tmpfs\0"
	"com.apple.AppleFSCompression.AppleFSCompressionTypeZlib\0"
	"com.apple.AppleFSCompression.AppleFSCompressionTypeDataless\0"
	"com.apple.filesystems.lifs\0"
	"com.apple.driver.AppleDiskImages2\0";
static const char fmt[] __attribute__((section(".text"), aligned(1))) = "anx loadkext %s: %d\n";
/* noinline: four inlined copies do not fit */
__attribute__((noinline)) static void one(const char *id)
{
	int r = ((load_t)LOAD_KEXT)(id, 0, 0, 0, 2, 0);
	((int (*)(const char *, ...))KPRINTF)(fmt, id, r);
}

/* The Sandbox and Quarantine stand-ins that were here are gone: AnathemaSandbox (tools/m27/kext/AnathemaSandbox)
 * registers "Sandbox" and its sysctls at boot, and Apple's own Quarantine.kext runs on it. */
void anx_loadkexts(void)
{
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
