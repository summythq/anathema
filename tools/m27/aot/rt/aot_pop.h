/* How many bytes a translated Swift async function pops when it returns to native code (aot_enter_c, aot_enter).
 *
 * On x86_64 an async (swifttailcc) callee pops its whole stack argument area, 8 bytes at least: 6 integer words go in
 * registers, the rest on the stack, and the area is padded so that rsp stays aligned (8 words: 24 bytes). Async
 * functions reach each other by jmp: one that jumps to a callee with a larger area moves the return address down
 * first. The function that finally returns is called from the Swift runtime's job loop (`call; sub rsp, 8`), whose own
 * callee had an area of 8, so nothing at the return site tells the size. Popping 8 for a callee of 24 left the job
 * loop's stack 16 bytes off; its epilogue then popped stale words and returned to 0 (sharingd).
 *
 * What does tell it: a call site always runs with the same distance between its frame pointer and its stack pointer, and
 * async functions hand the caller's rbp on unchanged. So
 *     caller's rbp - address of the return slot - 8  ==  constant of the site + bytes to pop
 * and the constant is the smallest value seen at this site minus 8 (an area is never smaller, and every task starts
 * with one of 8). `lo` is what the callee's own code shows it takes (Program::async_pop, a lower bound: an argument
 * nobody reads does not show). It sets the constant right when the very first entry at a site already has a large area.
 *
 * No Darwin or runtime dependency: tests/async_pop builds it natively. */
#ifndef AOT_POP_H
#define AOT_POP_H

#define AOT_SITES 64
#define AOT_SITE_SETTLED 64 /* entries after which a site's constant is not lowered on a lower bound's word alone */
#define AOT_POP_MAX (8 * (2 + 128 + 1)) /* x6, x7 and XSTACK_MAX words, padded */

typedef struct aot_site {
    u64 ret; /* the return address; 0: free */
    u64 k;   /* rbp - rsp at the site after the callee popped; ~0: not known yet */
    u32 n;   /* entries seen */
} aot_site;

/* Bytes to pop after the return address, or 0 if the numbers contradict each other (the caller traps: a wrong guess
 * would corrupt the native caller's stack without a sign). */
static u64 aot_async_pop(aot_site *tab, u64 ret, u64 rbp, u64 slot, u64 lo) {
    if (lo < 8) lo = 8; /* translated by an m27aot that did not say */
    u64 frame = rbp - slot - 8;
    /* rbp is not a frame pointer of this stack: only the callee's own code is left to go by */
    if (rbp <= slot || frame > 65536 || (frame & 7)) return lo;
    /* the caller's frame pointer is above its stack pointer, so no callee pops more than `frame`: a larger bound from
     * the callee's code is wrong (it over-counted; WallpaperAgent's resume functions said 184 to a job loop at 112 that
     * had given 8) and the site's own numbers decide */
    if (frame < lo) lo = 8;
    aot_site *s = 0;
    for (u32 i = 0; i < AOT_SITES; i++) {
        aot_site *t = &tab[(ret / 4 + i) % AOT_SITES];
        u64 r = __atomic_load_n(&t->ret, __ATOMIC_ACQUIRE);
        if (!r && __atomic_compare_exchange_n(&t->ret, &r, ret, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) r = ret;
        if (r == ret) {
            s = t;
            break;
        }
    }
    if (!s) return lo;
    /* stored off by one, so that a zeroed table reads as "not known yet" */
    u64 seen = __atomic_fetch_add(&s->n, 1, __ATOMIC_RELAXED);
    u64 k = __atomic_load_n(&s->k, __ATOMIC_RELAXED) - 1;
    while (frame - lo < k) {
        u64 old = k + 1;
        if (k != ~0ull && lo > 8 && seen >= AOT_SITE_SETTLED) return 0;
        if (__atomic_compare_exchange_n(&s->k, &old, frame - lo + 1, 0, __ATOMIC_RELAXED, __ATOMIC_RELAXED)) {
            k = frame - lo;
            break;
        }
        k = old - 1;
    }
    u64 pop = frame - k;
    return (pop & 15) == 8 && pop <= AOT_POP_MAX ? pop : 0;
}

/* Whether the callee entered with this entry word, for the x86 caller whose return address is at rsp[0], may be an async
 * function that pops: the caller re-reserves with `sub rsp, 8` (48 83 ec 08) right after the call. An entry whose arm
 * code returns with `ret` (bit 32, set by m27aot) is no async function. A frame the runtime builds itself for a native
 * adapter (aot_rt.c sret_cb_call) has no return address, rsp[0] = 0: its adapter returns plainly. Reading the code at 0
 * was mds's SIGSEGV on every query, through the struct-returning path filter SpotlightIndex calls (entry words from
 * aot_find_fn keep only the low 32 bits, so bit 32 is clear there). */
static int aot_async_ret(u64 entry, const u64 *rsp) {
    u32 code;
    if (entry >> 32 & 1 || !rsp[0]) return 0;
    __builtin_memcpy(&code, (const void *)rsp[0], 4); /* a return address has any alignment */
    return code == 0x08ec8348;
}

/* The same bytes also follow ordinary calls (padding before the next call's stack arguments), and m27aot cannot always
 * tell that a function is not async: one whose only exits are jumps through a register (closure forwarders,
 * reabstraction thunks) has no `ret` to go by. Popping 8 bytes for such a call leaves the native caller, and everything
 * it calls, on a stack that is off by 8, until an aligned SSE access faults (Weather with Metal on: a general protection
 * fault in swift_getGenericMetadata). Native async functions reach each other by jmp, so the only `call` an async
 * function returns to is the job loop's, in libswift_Concurrency. `lib` names the library a return address is in (NULL:
 * not known, then the bytes decide alone); the answer is kept per return address. */
#define AOT_CALLERS 256
static int aot_async_caller(u64 *tab, u64 ret, const char *(*lib)(u64 ret)) {
    u64 *e = &tab[(ret ^ ret >> 8) % AOT_CALLERS];
    u64 v = __atomic_load_n(e, __ATOMIC_RELAXED);
    if (v >> 1 == ret) return v & 1;
    const char *p = lib(ret), *b = p;
    if (!p) return 1;
    for (; *p; p++)
        if (*p == '/') b = p + 1;
    int yes = !__builtin_strcmp(b, "libswift_Concurrency.dylib");
    __atomic_store_n(e, ret << 1 | (u64)yes, __ATOMIC_RELAXED);
    return yes;
}

#endif
