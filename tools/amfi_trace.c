/*
 * AMFI interface call log (boot arg anx_amfi_trace=1, crates/anathema-xboot/src/boot_data.rs write_amfi_trace).
 *
 * The kernel calls AMFI only through the table its `amfi` global points at (xnu libkern/amfi/amfi.c), which the loader
 * fills before macOS starts. To learn which slots it calls, from where, and whether AnathemaAMFI had started by then,
 * the loader can point `amfi` at a second table whose every slot is a small thunk: it records the call here and then
 * jumps to what the real table holds for that slot, with every argument register and the stack as the caller left
 * them, so the answer is the same as without the log.
 *
 * The record is one entry per (slot, return address): calls before and after AnathemaAMFI set `started`, the sequence
 * number and TSC of the first call. The loader prints where the region is; the host reads it out of guest memory
 * (QEMU pmemsave) and resolves the return addresses with the kernel's symbol table.
 *
 * Built by NAME=amfi_trace tools/mkamfi.sh: `hdr` at offset 0 (the kext finds it by its magic, 0x800 after the table
 * `amfi` points at), the entry at 0x80.
 */
typedef unsigned long u64;
typedef unsigned int u32;

struct ent {
	u64 key; /* 1 << 63 | slot << 48 | low 48 bits of the return address; 0 = free */
	u32 before, after;
	u64 first_seq, first_tsc;
};

struct hdr {
	char magic[16];
	u64 table; /* the interface table the thunks hand on to */
	u64 ents; /* struct ent[nents], nents a power of two */
	u32 nents;
	volatile u32 started; /* AnathemaAMFI sets it when it starts */
	u64 seq; /* calls so far */
	u64 start_seq, start_tsc; /* written by AnathemaAMFI with `started` */
	u32 overflow; /* calls that found no free entry */
};

__attribute__((section(".head"), used)) struct hdr hdr = { "ANXAMFITRACE1" };

static inline u64 rdtsc(void)
{
	u32 lo, hi;
	__asm__ volatile("rdtsc" : "=a"(lo), "=d"(hi));
	return (u64)hi << 32 | lo;
}

__attribute__((used)) u64 anx_trace_record(u32 slot, u64 ra)
{
	struct ent *e = (struct ent *)hdr.ents;
	u64 s = __atomic_fetch_add(&hdr.seq, 1, __ATOMIC_RELAXED);
	u64 key = 1ul << 63 | (u64)(slot & 0x7fff) << 48 | (ra & 0xffffffffffffull);
	int after = hdr.started != 0;
	u32 m = hdr.nents - 1, h = (u32)((ra * 0x9e3779b97f4a7c15ull) >> 40) ^ slot;
	for (u32 i = 0; i <= m; i++) {
		struct ent *x = &e[(h + i) & m];
		u64 k = __atomic_load_n(&x->key, __ATOMIC_ACQUIRE);
		if (k == 0) {
			u64 z = 0;
			if (__atomic_compare_exchange_n(&x->key, &z, key, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) {
				x->first_seq = s;
				x->first_tsc = rdtsc();
				k = key;
			} else {
				k = z;
			}
		}
		if (k == key) {
			__atomic_fetch_add(after ? &x->after : &x->before, 1, __ATOMIC_RELAXED);
			return ((u64 *)hdr.table)[slot];
		}
	}
	__atomic_fetch_add(&hdr.overflow, 1, __ATOMIC_RELAXED);
	return ((u64 *)hdr.table)[slot];
}

/*
 * A thunk enters here with eax = slot and the stack: saved rax, a free word, the caller's return address. Everything
 * the callee could read as an argument is saved and restored; the free word gets the real slot function, which `ret`
 * then enters with rsp back on the caller's return address.
 */
__asm__(".section .text.entry,\"ax\"\n"
	"anx_trace_entry:\n"
	"push %rdi\n push %rsi\n push %rdx\n push %rcx\n push %r8\n push %r9\n push %r10\n push %r11\n"
	"sub $8, %rsp\n" /* rsp % 16 == 0 at the call */
	"mov %eax, %edi\n"
	"mov 88(%rsp), %rsi\n"
	"call anx_trace_record\n"
	"mov %rax, 80(%rsp)\n"
	"add $8, %rsp\n"
	"pop %r11\n pop %r10\n pop %r9\n pop %r8\n pop %rcx\n pop %rdx\n pop %rsi\n pop %rdi\n"
	"pop %rax\n"
	"ret\n");
