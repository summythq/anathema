// Function entries of 4 bytes (a lone `b`) in a run too long for any of them to have a free slot in `jmp rel8` range:
// x86 code must never be handed their arm address (src/entries.rs). Each line takes the address of one in a different
// way and has libdispatch (x86_64 in the guest) call it. Before the fix every line but "data" and "rel-text" died of
// SIGILL, the crash of NotificationCenter and searchpartyuseragent.
// Build (macOS):  clang -arch arm64 -O1 tests/noroom_test.c -o nr
// Build (Linux):  clang -target arm64-apple-macos14 -isysroot $SDK -fuse-ld=lld -O1 tests/noroom_test.c -o nr
// Run:  m27aot nr -o nr.x86 --work w;  ./nr.x86     every line must end in "ok", the last must be "all ok"
// m27aot must report untracked places (the "spill" and "literal" ways go through the runtime's SIGILL handler).
#include <dispatch/dispatch.h>
#include <dlfcn.h>
#include <stdio.h>

// thunk K: `b impl_K`; impl_K: store K at x0. 600 thunks in a row, so those in the middle have no room.
__asm__(
    ".text\n.p2align 2\n"
    "_nr_store: str w1, [x0]\n ret\n"
    ".macro IMPL k\n_nr_impl\\k: mov w1, #\\k\n b _nr_store\n.endm\n"
    // .alt_entry keeps them and the functions below one atom, which Mach-O needs for an `adr` from one to another
    ".macro THUNK k\n.globl _nr_thunk\\k\n.alt_entry _nr_thunk\\k\n_nr_thunk\\k: b _nr_impl\\k\n.endm\n"
    ".altmacro\n"
    ".macro TENS m, from\n .set i, \\from\n .rept 100\n \\m %i\n .set i, i + 1\n .endr\n.endm\n"
    "TENS IMPL, 0\nTENS IMPL, 100\nTENS IMPL, 200\nTENS IMPL, 300\nTENS IMPL, 400\nTENS IMPL, 500\n"
    "TENS THUNK, 0\nTENS THUNK, 100\nTENS THUNK, 200\nTENS THUNK, 300\nTENS THUNK, 400\nTENS THUNK, 500\n"

    ".globl _by_adr\n.alt_entry _by_adr\n_by_adr: adr x0, _nr_thunk300\n ret\n"
    ".globl _by_adrp\n.alt_entry _by_adrp\n_by_adrp: adrp x0, _nr_thunk301@PAGE\n nop\n add x0, x0, _nr_thunk301@PAGEOFF\n ret\n"
    // the page in one block, the offset in others
    ".globl _by_blocks\n.alt_entry _by_blocks\n_by_blocks: adrp x9, _nr_thunk302@PAGE\n cbz w0, 1f\n add x0, x9, _nr_thunk302@PAGEOFF\n ret\n"
    "1: add x0, x9, _nr_thunk303@PAGEOFF\n ret\n"
    // a sum on top of another such entry
    ".globl _by_sum\n.alt_entry _by_sum\n_by_sum: adr x8, _nr_thunk304\n add x0, x8, #4\n ret\n"
    // signed at run time, as arm64e does with every function pointer it makes
    ".globl _by_pac\n.alt_entry _by_pac\n_by_pac: adr x16, _nr_thunk306\n hint #0x18\n mov x0, x16\n ret\n"
    // the page spilled to the stack: not followed, has to go through the trap
    ".globl _by_spill\n_by_spill: adrp x8, _nr_thunk307@PAGE\n str x8, [sp, #-16]!\n ldr x9, [sp], #16\n"
    " add x0, x9, _nr_thunk307@PAGEOFF\n ret\n"
    // a 32-bit offset from a constant pool
    ".globl _by_literal\n_by_literal: adr x8, _by_literal\n ldrsw x9, Lpool\n add x0, x8, x9\n ret\n"
    ".data_region\nLpool: .long _nr_thunk308 - _by_literal\n.end_data_region\n"
    // a 32-bit relative pointer in constant data, the way Swift metadata names functions
    ".section __TEXT,__const\n.p2align 2\n_nr_rel: .long _nr_thunk309 - _nr_rel\n"
    ".section __DATA,__data\n.p2align 3\n_nr_reld: .long _nr_thunk310 - _nr_reld\n .long 7\n"
    ".text\n.globl _by_rel\n_by_rel: adrp x8, _nr_rel@PAGE\n add x8, x8, _nr_rel@PAGEOFF\n ldrsw x9, [x8]\n add x0, x8, x9\n ret\n"
    ".globl _by_reld\n_by_reld: adrp x8, _nr_reld@PAGE\n add x8, x8, _nr_reld@PAGEOFF\n ldrsw x9, [x8]\n add x0, x8, x9\n ret\n");

typedef void (*fn)(void *);
extern fn by_adr(void), by_adrp(void), by_blocks(int), by_sum(void), by_pac(void), by_spill(void), by_literal(void), by_rel(void), by_reld(void);
extern void nr_thunk311(void *), nr_thunk313(void *);
static fn volatile in_data = nr_thunk311;

static int bad;
static dispatch_queue_t q;
static void check(const char *how, fn f, int want) {
  volatile int lifted = -1, x86 = -1;
  f((void *)&lifted); // called by lifted code
  dispatch_sync_f(q, (void *)&x86, f); // called by x86 code
  int ok = lifted == want && x86 == want;
  bad |= !ok;
  printf("%-9s %d %d %s\n", how, lifted, x86, ok ? "ok" : "WRONG");
  fflush(stdout);
}

int main(void) {
  q = dispatch_queue_create("nr", NULL);
  check("data", in_data, 311);
  check("rel-text", by_rel(), 309);
  check("rel-data", by_reld(), 310);
  check("adr", by_adr(), 300);
  check("adrp+add", by_adrp(), 301);
  check("blocks", by_blocks(1), 302);
  check("blocks2", by_blocks(0), 303);
  check("sum", by_sum(), 305);
  check("pac", by_pac(), 306);
  check("compiler", nr_thunk313, 313);
  check("export", (fn)dlsym(RTLD_DEFAULT, "nr_thunk312"), 312);
  check("spill", by_spill(), 307);
  check("literal", by_literal(), 308);
  check("spill", by_spill(), 307); // the handler stays installed
  // one function, one address, however it is made
  fn d = (fn)dlsym(RTLD_DEFAULT, "nr_thunk311");
  bad |= d != in_data;
  printf("same pointer %s\n", d == in_data ? "ok" : "WRONG");
  puts(bad ? "FAILED" : "all ok");
  return bad;
}
