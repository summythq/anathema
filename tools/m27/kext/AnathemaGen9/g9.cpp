// g9.cpp: see g9.h. SPDX-License-Identifier: MIT
// What the chip needs (context image, page table entries, submission, status entries, reset, workarounds, cache tables) is taken
// from Linux's i915, as OpenBSD carries it (revision 2bf812c, sys/dev/pci/drm/i915/gt: intel_lrc.c, intel_execlists_submission.c,
// gen8_engine_cs.c, gen8_ppgtt.c, intel_reset.c, intel_workarounds.c, intel_mocs.c, intel_sseu.c, intel_tlb.c, intel_renderstate.c;
// and intel_uncore.c, include/drm/intel/pciids.h for the devices), rewritten for one engine and one lock. That code is
//   Copyright (c) 2003-2024 Intel Corporation
// Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files
// (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge,
// publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so,
// subject to the following conditions: The above copyright notice and this permission notice (including the next paragraph) shall be
// included in all copies or substantial portions of the Software.
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE
// FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
// CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
#include "g9.h"
#include "g9_regs.h"
#include "g9_state.h"
#include <string.h>

#define LOG(...) h->ops.log(h->ops.ctx, __VA_ARGS__)
static uint32_t rd(G9 *h, uint32_t r) { return h->ops.rd(h->ops.ctx, r); }
static void wr(G9 *h, uint32_t r, uint32_t v) { h->ops.wr(h->ops.ctx, r, v); }
static uint64_t now(G9 *h) { return h->ops.now(h->ops.ctx); }
static void udelay(G9 *h, uint32_t us) { h->ops.delay(h->ops.ctx, us); }
static void barrier() { __sync_synchronize(); }
static const uint64_t MS = 1000000;

static bool waitReg(G9 *h, uint32_t r, uint32_t mask, uint32_t want, uint32_t us)
{
	for (uint64_t end = now(h) + us * 1000ull;;) {
		const bool late = now(h) > end;                 // looked at before the register: a long pause of ours isn't the chip's
		if ((rd(h, r) & mask) == want) return true;
		if (late) return false;
		udelay(h, 2);
	}
}

// ---- the chips. Broxton and Gemini Lake are Gen9 too, but with other caches and no shared last level cache: not here
static const G9Chip kChips[] = {
	{0x1902, G9_SKL, 1, "HD Graphics 510"}, {0x1906, G9_SKL, 1, "HD Graphics 510"}, {0x190a, G9_SKL, 1, "HD Graphics"}, {0x190b, G9_SKL, 1, "HD Graphics 510"},
	{0x190e, G9_SKL, 1, "HD Graphics"}, {0x1913, G9_SKL, 1, "HD Graphics"}, {0x1915, G9_SKL, 1, "HD Graphics"}, {0x1917, G9_SKL, 1, "HD Graphics"},
	{0x1912, G9_SKL, 2, "HD Graphics 530"}, {0x1916, G9_SKL, 2, "HD Graphics 520"}, {0x191a, G9_SKL, 2, "HD Graphics"}, {0x191b, G9_SKL, 2, "HD Graphics 530"},
	{0x191d, G9_SKL, 2, "HD Graphics P530"}, {0x191e, G9_SKL, 2, "HD Graphics 515"}, {0x1921, G9_SKL, 2, "HD Graphics 520"},
	{0x1923, G9_SKL, 3, "HD Graphics 535"}, {0x1926, G9_SKL, 3, "Iris Graphics 540"}, {0x1927, G9_SKL, 3, "Iris Graphics 550"}, {0x192a, G9_SKL, 3, "HD Graphics"},
	{0x192b, G9_SKL, 3, "Iris Graphics 555"}, {0x192d, G9_SKL, 3, "Iris Graphics P555"},
	{0x1932, G9_SKL, 4, "Iris Pro Graphics 580"}, {0x193a, G9_SKL, 4, "Iris Pro Graphics P580"}, {0x193b, G9_SKL, 4, "Iris Pro Graphics 580"}, {0x193d, G9_SKL, 4, "Iris Pro Graphics P580"},
	{0x5902, G9_KBL, 1, "HD Graphics 610"}, {0x5906, G9_KBL, 1, "HD Graphics 610"}, {0x5908, G9_KBL, 1, "HD Graphics"}, {0x590a, G9_KBL, 1, "HD Graphics"},
	{0x590b, G9_KBL, 1, "HD Graphics 610"}, {0x590e, G9_KBL, 1, "HD Graphics"}, {0x5913, G9_KBL, 1, "HD Graphics"}, {0x5915, G9_KBL, 1, "HD Graphics"},
	{0x5912, G9_KBL, 2, "HD Graphics 630"}, {0x5916, G9_KBL, 2, "HD Graphics 620"}, {0x5917, G9_KBL, 2, "UHD Graphics 620"}, {0x591a, G9_KBL, 2, "HD Graphics P630"},
	{0x591b, G9_KBL, 2, "HD Graphics 630"}, {0x591c, G9_KBL, 2, "UHD Graphics 615"}, {0x591d, G9_KBL, 2, "HD Graphics P630"}, {0x591e, G9_KBL, 2, "HD Graphics 615"},
	{0x5921, G9_KBL, 2, "HD Graphics 620"}, {0x87c0, G9_KBL, 2, "UHD Graphics 617"},
	{0x5923, G9_KBL, 3, "HD Graphics 635"}, {0x5926, G9_KBL, 3, "Iris Plus Graphics 640"}, {0x5927, G9_KBL, 3, "Iris Plus Graphics 650"}, {0x593b, G9_KBL, 4, "HD Graphics"},
	{0x3e90, G9_CFL, 1, "UHD Graphics 610"}, {0x3e93, G9_CFL, 1, "UHD Graphics 610"}, {0x3e99, G9_CFL, 1, "UHD Graphics 610"}, {0x3e9c, G9_CFL, 1, "UHD Graphics 610"},
	{0x3ea1, G9_CFL, 1, "UHD Graphics 610"}, {0x3ea4, G9_CFL, 1, "UHD Graphics"},
	{0x3e91, G9_CFL, 2, "UHD Graphics 630"}, {0x3e92, G9_CFL, 2, "UHD Graphics 630"}, {0x3e94, G9_CFL, 2, "UHD Graphics P630"}, {0x3e96, G9_CFL, 2, "UHD Graphics P630"},
	{0x3e98, G9_CFL, 2, "UHD Graphics 630"}, {0x3e9a, G9_CFL, 2, "UHD Graphics P630"}, {0x3e9b, G9_CFL, 2, "UHD Graphics 630"}, {0x3ea0, G9_CFL, 2, "UHD Graphics 620"},
	{0x3ea3, G9_CFL, 2, "UHD Graphics"}, {0x3ea9, G9_CFL, 2, "UHD Graphics 620"}, {0x87ca, G9_CFL, 2, "UHD Graphics"},
	{0x3ea2, G9_CFL, 3, "UHD Graphics"}, {0x3ea5, G9_CFL, 3, "Iris Plus Graphics 655"}, {0x3ea6, G9_CFL, 3, "Iris Plus Graphics 645"},
	{0x3ea7, G9_CFL, 3, "HD Graphics"}, {0x3ea8, G9_CFL, 3, "Iris Plus Graphics 655"},
	{0x9b21, G9_CML, 1, "UHD Graphics"}, {0x9ba2, G9_CML, 1, "UHD Graphics"}, {0x9ba4, G9_CML, 1, "UHD Graphics"}, {0x9ba5, G9_CML, 1, "UHD Graphics 610"},
	{0x9ba8, G9_CML, 1, "UHD Graphics 610"}, {0x9baa, G9_CML, 1, "UHD Graphics"}, {0x9bac, G9_CML, 1, "UHD Graphics"},
	{0x9b41, G9_CML, 2, "UHD Graphics"}, {0x9bc2, G9_CML, 2, "UHD Graphics"}, {0x9bc4, G9_CML, 2, "UHD Graphics"}, {0x9bc5, G9_CML, 2, "UHD Graphics 630"},
	{0x9bc6, G9_CML, 2, "UHD Graphics P630"}, {0x9bc8, G9_CML, 2, "UHD Graphics 630"}, {0x9bca, G9_CML, 2, "UHD Graphics"}, {0x9bcc, G9_CML, 2, "UHD Graphics"},
	{0x9be6, G9_CML, 2, "UHD Graphics P630"}, {0x9bf6, G9_CML, 2, "UHD Graphics P630"},
};
const G9Chip *g9Probe(uint16_t device)
{
	for (const G9Chip &c : kChips) if (c.device == device) return &c;
	return nullptr;
}
uint32_t g9GgttEntries(uint16_t gmchCtl) { const uint32_t s = gmchCtl >> 6 & 3; return s ? (1u << s << 20) / 8 : 0; }

// ---- where things are in the GGTT: the fixed pages, then for each client its context and its ring, each with a page behind it that
// shows the chip's scratch page, because it reads ahead
enum { P_HWSP, P_CRUMBS, P_WA, P_SCRATCH, P_STATE, FIXED_PAGES, FIXED_ENTRIES = 8,
       SPACE_ENTRIES = G9_CTX_PAGES + 1 + G9_RING_PAGES + 1, RING_BYTES = G9_RING_PAGES * 4096, CRUMB_STRIDE = 64, RUN_JOBS = 4 };
static_assert(G9_SPACES * CRUMB_STRIDE <= 4096, "one page of breadcrumbs");
static uint32_t fixedAddr(const G9 *h, uint32_t page) { return (h->base + page) << 12; }
static uint32_t *fixedCpu(G9 *h, uint32_t page) { return (uint32_t *)h->fixed.cpu + page * 1024; }
static uint32_t entries() { return FIXED_ENTRIES + G9_SPACES * SPACE_ENTRIES; }
static void pte(G9 *h, uint32_t e, uint64_t bus) { h->ops.wrPte(h->ops.ctx, e, bus | PTE_PRESENT); }
static uint64_t scratchBus(const G9 *h) { return h->fixed.bus[P_SCRATCH]; }
static void ggttFlush(G9 *h) { barrier(); wr(h, FLSH_CNTL, FLSH_CNTL_EN); rd(h, FLSH_CNTL); }
static volatile uint32_t *hwsp(G9 *h) { return fixedCpu(h, P_HWSP); }
static volatile uint32_t *crumb(G9 *h, const G9Space *s) { return fixedCpu(h, P_CRUMBS) + s->idx * CRUMB_STRIDE / 4; }
static uint32_t *regs(G9Space *s) { return (uint32_t *)s->ctx.cpu + 1024; }        // the page of the image with the ring's registers

// ---- page tables: 4 levels of 512 entries; what isn't mapped leads to the client's own scratch page
struct G9Table { G9Mem m; uint32_t used, size; G9Table *kid[1]; };      // kid: 512 of them, none in the last level
static uint64_t tableEntry(uint64_t bus) { return bus | PTE_PRESENT | PTE_RW; }
static uint64_t scratchEntry(const G9Space *s, int level)               // what an empty entry of a table of this level holds
{
	return level ? s->scratch.bus[level] | PTE_PRESENT | PTE_RW | PTE_UNCACHED : s->scratch.bus[0] | PTE_PRESENT | PTE_RW | PTE_UNCACHED;
}
static G9Table *newTable(G9 *h, const G9Space *s, int level)
{
	const uint32_t size = (uint32_t)(sizeof(G9Table) + (level ? 511 * sizeof(G9Table *) : 0));
	G9Table *t = (G9Table *)h->ops.heap(h->ops.ctx, size);
	if (!t) return nullptr;
	if (!h->ops.alloc(h->ops.ctx, 1, &t->m)) { h->ops.unheap(h->ops.ctx, t, size); return nullptr; }
	t->size = size;
	for (int i = 0; i < 512; i++) ((uint64_t *)t->m.cpu)[i] = scratchEntry(s, level);
	return t;
}
static void freeTable(G9 *h, G9Table *t, int level)
{
	if (level) for (int i = 0; i < 512; i++) if (t->kid[i]) freeTable(h, t->kid[i], level - 1);
	h->ops.free(h->ops.ctx, &t->m);
	h->ops.unheap(h->ops.ctx, t, t->size);
}
static uint32_t slot(uint64_t va, int level) { return va >> (12 + 9 * level) & 511; }
static G9Table *leaf(G9Space *s, uint64_t va)
{
	G9Table *t = s->top;
	for (int l = 3; l && t; l--) t = t->kid[slot(va, l)];
	return t;
}
static bool pruneTable(G9 *h, G9Space *s, G9Table *t, int level)        // only when the chip has forgotten them; true: t is empty
{
	if (level) for (int i = 0; i < 512; i++)
		if (t->kid[i] && pruneTable(h, s, t->kid[i], level - 1)) {
			((volatile uint64_t *)t->m.cpu)[i] = scratchEntry(s, level);
			freeTable(h, t->kid[i], level - 1);
			t->kid[i] = nullptr;
			t->used--;
		}
	return !t->used;
}
// 48 bits, given as they are or with bit 47 repeated above, as Mesa does
static bool rangeOk(uint64_t *va, uint64_t bytes)
{
	const uint64_t top = *va >> 47;
	if (top != 0 && top != 1 && top != 0x1ffff) return false;
	*va &= (1ull << 48) - 1;
	return bytes && bytes <= (1ull << 48) - *va;
}

int g9Unmap(G9 *, G9Space *s, uint64_t va, uint64_t pages)
{
	if (pages > 1ull << 36 || va & 4095 || !rangeOk(&va, pages << 12)) return G9_EINVAL;
	for (uint64_t i = 0; i < pages;) {
		const uint64_t a = va + (i << 12);
		G9Table *t = leaf(s, a);
		const uint32_t at = slot(a, 0);
		uint64_t n = 512 - at;
		if (n > pages - i) n = pages - i;
		if (t) for (uint32_t k = at; k < at + n; k++) {
			volatile uint64_t *e = (volatile uint64_t *)t->m.cpu + k;
			if (*e == scratchEntry(s, 0)) continue;
			*e = scratchEntry(s, 0);
			s->flush = true;
			if (!--t->used) s->prune = true;
		}
		i += n;
	}
	barrier();
	return G9_OK;
}
int g9Map(G9 *h, G9Space *s, uint64_t va, const uint64_t *bus, uint64_t pages, uint32_t flags)
{
	if (s->dead) return G9_EDEAD;
	if (pages > 1ull << 36 || va & 4095 || !rangeOk(&va, pages << 12) || flags & ~(uint32_t)(G9_MAP_READONLY | G9_MAP_UNCACHED)) return G9_EINVAL;
	const uint64_t bits = PTE_PRESENT | (flags & G9_MAP_READONLY ? 0 : PTE_RW) | (flags & G9_MAP_UNCACHED ? PTE_UNCACHED : PTE_WB);
	for (uint64_t i = 0; i < pages; i++) {
		if (bus[i] & 4095 || bus[i] >> 39) return G9_EINVAL;            // the chip has 39 address lines
		const uint64_t a = va + (i << 12);
		const G9Table *t = leaf(s, a);
		if (t && ((uint64_t *)t->m.cpu)[slot(a, 0)] != scratchEntry(s, 0)) return G9_EINVAL;       // unmapped first, so that nobody forgets what the chip still holds
	}
	for (uint64_t i = 0; i < pages; i++) {
		const uint64_t a = va + (i << 12);
		G9Table *t = s->top;
		for (int l = 3; l; l--) {
			G9Table *&k = t->kid[slot(a, l)];
			if (!k) {
				if (!(k = newTable(h, s, l - 1))) { if (i) g9Unmap(h, s, va, i); s->prune = s->flush = true; return G9_ENOMEM; }
				barrier();                                              // filled before it can be found
				((volatile uint64_t *)t->m.cpu)[slot(a, l)] = tableEntry(k->m.bus[0]);
				t->used++;
			}
			t = k;
		}
		((volatile uint64_t *)t->m.cpu)[slot(a, 0)] = bus[i] | bits;
		t->used++;
	}
	barrier();                                          // each job begins with an invalidation of the TLB: the next one sees them
	return G9_OK;
}

// ---- what goes into rings and batches
struct Out {
	uint32_t *p; uint32_t n;
	void dw(uint32_t v) { p[n++] = v; }
	void pipe(uint32_t flags, uint32_t addr = 0, uint32_t v = 0) { dw(PIPE_CONTROL); dw(flags); dw(addr); dw(0); dw(v); dw(0); }
	void lri(const uint32_t (*r)[2], uint32_t c) { dw(MI_LRI | (2 * c - 1)); for (uint32_t i = 0; i < c; i++) { dw(r[i][0]); dw(r[i][1]); } dw(MI_NOOP); }
};
static bool earlyKbl(const G9 *h) { return h->chip->family == G9_KBL && h->cfg.revision < 2; }
static void invalidate(const G9 *h, Out &o)             // gen8_emit_flush_rcs, EMIT_INVALIDATE
{
	o.pipe(0);                                          // Gen9 wants an empty one before the vertex cache is invalidated
	if (earlyKbl(h)) o.pipe(PC_DC_FLUSH);               // WaForGAMHang
	o.pipe(PC_CS_STALL | PC_TLB_INV | PC_INSTRUCTION_INV | PC_TEXTURE_INV | PC_VF_INV | PC_CONST_INV | PC_STATE_INV | PC_QW_WRITE | PC_STORE_INDEX, HWSP_SCRATCH);
	if (earlyKbl(h)) o.pipe(PC_CS_STALL);
}
static void finish(G9 *h, const G9Space *s, Out &o, uint32_t value)     // gen8_emit_fini_breadcrumb_rcs
{
	o.pipe(PC_CS_STALL | PC_TLB_INV | PC_RT_FLUSH | PC_DEPTH_FLUSH | PC_DC_FLUSH);
	o.pipe(PC_FLUSH_ENABLE | PC_CS_STALL | PC_QW_WRITE | PC_GLOBAL_GTT, fixedAddr(h, P_CRUMBS) + s->idx * CRUMB_STRIDE, value);
	o.dw(MI_USER_INTERRUPT);
	o.dw(MI_ARB_ON_OFF | MI_ARB_ENABLE);
	o.dw(MI_ARB_CHECK);
	o.dw(MI_NOOP);
}

// Runs at each change of context, before anything of the new one (gen9_init_indirectctx_bb). The flush of the level 3 cache in it also
// clears shared local memory and what the last client left in the execution units (CVE-2019-14615): it must never be left out
static void waBatch(G9 *h)
{
	Out o = {fixedCpu(h, P_WA), 0};
	static const uint32_t r[][2] = {
		{COMMON_SLICE_CHICKEN2, off(1 << 12)},          // WaDisableGatherAtSetShaderCommonSlice
		{FF_SLICE_CHICKEN, on(1 << 1)}, {_3D_CHICKEN3, on(1 << 12)},        // provoking vertex fixes
	};
	static const uint32_t flushLines[][2] = {{L3SQCREG4, 0x40400000 | 1 << 21}};
	const uint32_t keep = fixedAddr(h, P_SCRATCH) + 256;
	o.dw(MI_ARB_ON_OFF);
	o.dw(MI_SRM | MI_GLOBAL_GTT); o.dw(L3SQCREG4); o.dw(keep); o.dw(0);     // WaFlushCoherentL3CacheLinesAtContextSwitch
	o.dw(MI_LRI | 1); o.dw(flushLines[0][0]); o.dw(flushLines[0][1]);
	o.pipe(PC_CS_STALL | PC_DC_FLUSH);
	o.dw(MI_LRM | MI_GLOBAL_GTT); o.dw(L3SQCREG4); o.dw(keep); o.dw(0);
	o.pipe(PC_FLUSH_L3 | PC_STORE_INDEX | PC_CS_STALL | PC_QW_WRITE, HWSP_SCRATCH);     // WaClearSlmSpaceAtContextSwitch
	o.lri(r, 3);
	o.dw(MI_ARB_ON_OFF | MI_ARB_ENABLE);
	while (o.n % 16) o.dw(MI_NOOP);
	h->waLines = o.n / 16;
}

static uint32_t powerState(const G9 *h)                 // every unit on: Gen9 may otherwise leave some off (intel_sseu_make_rpcs)
{
	const uint32_t slices = (uint32_t)__builtin_popcount(h->slices);
	return 1u << 31 | (slices > 1 ? 1u << 18 | slices << 15 : 0) | 8 << 4 | 8;
}
// The registers in a context's image: load commands with their registers, which the chip runs when it loads the context
static void image(G9 *h, G9Space *s, bool fresh)
{
	static const uint16_t a[] = {0x244, 0x34, 0x30, 0x38, 0x3c, 0x168, 0x140, 0x110, 0x11c, 0x114, 0x118, 0x1c0, 0x1c4, 0x1c8};
	static const uint16_t b[] = {0x3a8, 0x28c, 0x288, 0x284, 0x280, 0x27c, 0x278, 0x274, 0x270}, c[] = {0xc8};
	static const uint16_t d[] = {0x28, 0x9c, 0xc0, 0x178, 0x17c, 0x358, 0x170, 0x150, 0x154, 0x158, 0x41c,
		0x600, 0x604, 0x608, 0x60c, 0x610, 0x614, 0x618, 0x61c, 0x620, 0x624, 0x628, 0x62c, 0x630, 0x634, 0x638, 0x63c,
		0x640, 0x644, 0x648, 0x64c, 0x650, 0x654, 0x658, 0x65c, 0x660, 0x664, 0x668, 0x66c, 0x670, 0x674, 0x678, 0x67c, 0x68};
	uint32_t *r = regs(s);
	if (fresh) memset(r, 0, 4096);
	auto put = [&](uint32_t at, const uint16_t *o, uint32_t n, uint32_t posted) {
		r[at++] = MI_LRI | posted | (2 * n - 1);
		for (uint32_t i = 0; i < n; i++, at += 2) r[at] = RCS + o[i];
		return at;
	};
	put(1, a, 14, MI_LRI_POSTED);
	put(33, b, 9, MI_LRI_POSTED);
	put(65, c, 1, 0);
	const uint32_t end = put(81, d, 44, MI_LRI_POSTED);
	static_assert(sizeof d / 2 == 44 && sizeof a / 2 == 14 && sizeof b / 2 == 9, "as many as the chip saves");
	if (fresh) r[end] = MI_BATCH_END;
	r[CTX_CONTROL] = on(CTRL_NO_SYNC_SWITCH) | off(CTRL_RESTORE_INHIBIT | CTRL_SAVE_INHIBIT | CTRL_RS_ENABLE) | (fresh ? (uint32_t)CTRL_RESTORE_INHIBIT : 0);
	r[CTX_TIMESTAMP] = r[CTX_BB_OFFSET] = 0;
	r[CTX_PDP0_UDW] = (uint32_t)(s->top->m.bus[0] >> 32);
	r[CTX_PDP0_LDW] = (uint32_t)s->top->m.bus[0];
	r[CTX_WA_PTR] = fixedAddr(h, P_WA) | h->waLines;
	r[CTX_WA_OFFSET] = WA_OFFSET_GEN9;
	r[CTX_MI_MODE] = (r[CTX_MI_MODE] & ~(uint32_t)STOP_RING) | STOP_RING << 16;
	r[CTX_START] = (s->ggtt + G9_CTX_PAGES + 1) << 12;
	r[CTX_HEAD] = r[CTX_TAIL] = 0;
	r[CTX_CTL] = (RING_BYTES - 4096) | 1;
	r[CTX_PWR_CLK] = powerState(h);
}

// ---- the engine
static bool forcewake(G9 *h, bool want)
{
	static const uint32_t d[3][2] = {{FW_GT, FW_GT_ACK}, {FW_RENDER, FW_RENDER_ACK}, {FW_MEDIA, FW_MEDIA_ACK}};
	bool ok = true;
	for (auto &x : d) wr(h, x[0], want ? on(FW_KERNEL) : off(FW_KERNEL));
	for (auto &x : d) ok = waitReg(h, x[1], FW_KERNEL, want ? (uint32_t)FW_KERNEL : 0, 50000) && ok;
	h->awake = want && ok;
	return ok;
}
static void set(G9 *h, uint32_t r, uint32_t bits, uint32_t clear = 0) { wr(h, r, (rd(h, r) & ~clear) | bits); }
static void workarounds(G9 *h)                          // gen9_gt_workarounds_init and its family's, rcs_engine_wa_init, the lists of registers that clients may write
{
	const uint8_t f = h->chip->family;
	set(h, MCR_SELECTOR, (uint32_t)__builtin_ctz(h->slices) << 26 | (uint32_t)__builtin_ctz(h->subslices) << 24, 3 << 26 | 3 << 24);     // first: reads of the units' registers go to one that exists
	set(h, GAM_ECOCHK, 1 << 25 | (f == G9_SKL || f == G9_KBL ? 1 << 8 : 0));    // WaDisableHDCInvalidation, WaDisableKillLogic
	set(h, MMCD_MISC_CTRL, 1u << 31 | 1 << 27);         // WaCompressedResourceSamplerPbeMediaNewHashMode
	set(h, UCGCTL4, 1 << 14);                           // WaDisableGafsUnitClkGating
	if (f != G9_SKL || h->cfg.revision < 7) set(h, GAMT_ECO, 1 << 18);          // WaInPlaceDecompressionHang
	if (earlyKbl(h)) set(h, GAMT_CHKN, 1 << 28);        // WaDisableDynamicCreditSharing

	wr(h, FF_SLICE_CS_CHICKEN1, on(1 << 14));           // each context says itself where it may be interrupted
	set(h, GARBCNTL, 1 << 7);                           // WaEnableGapsTsvCreditFix
	wr(h, CSFE_CHICKEN1, on(1 << 2));                   // WaContextSwitchWithConcurrentTLBInvalidate
	set(h, SCRATCH1, 1 << 2, 1 << 8);                   // WaEnableLbsSlaRetryTimerDecrement; no atomics in the level 3 cache, they can hang it for good
	set(h, L3SQCREG4, 1 << 21, 1 << 22);                // WaOCLCoherentLineFlush; the same
	set(h, SCRATCH_LNCF1, 0, 1);

	uint32_t n = 0;
	wr(h, RING_NONPRIV0 + 4 * n++, CTX_PREEMPT);
	wr(h, RING_NONPRIV0 + 4 * n++, CS_CHICKEN1);
	wr(h, RING_NONPRIV0 + 4 * n++, HDC_CHICKEN1);
	wr(h, RING_NONPRIV0 + 4 * n++, COMMON_SLICE_CHICKEN2);
	wr(h, RING_NONPRIV0 + 4 * n++, f == G9_SKL || f == G9_KBL ? (uint32_t)L3SQCREG4 : PS_INVOCATION_COUNT | NONPRIV_RD | NONPRIV_RANGE_4);
	while (n < NONPRIV_SLOTS) wr(h, RING_NONPRIV0 + 4 * n++, RING_NOPID);
}
static void caches(G9 *h)                               // intel_mocs.c's skl_mocs_table: Mesa names its entries by number
{
	auto mocs = [](uint32_t i) -> uint32_t { return i == 0 ? 1 | 2 << 2 : i == 2 ? 3 | 2 << 2 | 3 << 4 : i == 63 ? 3 | 1 << 2 | 3 << 4 : 3 << 4; };
	auto l3 = [](uint32_t i) -> uint32_t { return (i == 0 || i == 63 ? 1u : 3u) << 4; };
	for (uint32_t i = 0; i < 64; i++) wr(h, MOCS0 + 4 * i, mocs(i));
	for (uint32_t i = 0; i < 32; i++) wr(h, LNCFCMOCS0 + 4 * i, l3(2 * i) | l3(2 * i + 1) << 16);
	// Private page attributes: 0 plain write-back, 1 combined writes, 2 write-back past the eDRAM, 3 uncached, 4 to 7 write-back with ages (bdw_setup_private_ppat)
	wr(h, PAT_LO, 0x07 | 0x09 << 8 | 0x03 << 16);
	wr(h, PAT_HI, 0x0b | 0x1b << 8 | 0x2b << 16 | 0x3bu << 24);
}
static void engineOn(G9 *h)                             // after each reset: it has forgotten all of this
{
	workarounds(h);
	caches(h);
	wr(h, RING_IMR, ~0u);                               // looked at, no interrupts yet
	wr(h, RING_HWSTAM, ~0u);
	wr(h, RING_MODE, on(RUN_LIST_ENABLE));
	wr(h, RING_MI_MODE, off(STOP_RING));
	wr(h, RING_HWS_PGA, fixedAddr(h, P_HWSP));
	rd(h, RING_HWS_PGA);
	wr(h, RING_EMR, ~0u);
	wr(h, RING_EIR, ~0u);
	if (const uint32_t e = rd(h, RING_ESR)) LOG("g9: the engine starts with an error, ESR %08x", e);
	wr(h, RING_EMR, ~1u);

	const uint32_t last = CSB_ENTRIES - 1;              // it writes entry 0 first (reset_csb_pointers)
	wr(h, RING_CSB_PTR, 0xffffu << 16 | last << 8 | last);
	rd(h, RING_CSB_PTR);
	volatile uint32_t *p = hwsp(h);
	h->csb = last;
	p[HWS_CSB_WRITE] = last;
	for (uint32_t i = 0; i < CSB_ENTRIES * 2; i++) p[HWS_CSB + i] = ~0u;
	barrier();
	wr(h, RING_CSB_PTR, 0xffffu << 16 | last << 8 | last);
	rd(h, RING_CSB_PTR);
}
static bool reset(G9 *h)                                // the render engine alone, never the display with it
{
	h->st.resets++;
	bool ok = false;
	for (int i = 0; i < 3 && !ok; i++) {
		wr(h, RING_MI_MODE, on(STOP_RING));             // Kaby Lake can hang the whole PC when it is reset in the middle of a batch
		const bool idle = waitReg(h, RING_MI_MODE, MODE_IDLE, MODE_IDLE, 1000);
		const uint32_t c = rd(h, RING_RESET_CTL);
		bool ready = true;
		if (c & RESET_CAT_ERROR) { wr(h, RING_RESET_CTL, on(RESET_CAT_ERROR)); ready = waitReg(h, RING_RESET_CTL, RESET_CAT_ERROR, 0, 700); }
		else if (!(c & RESET_READY)) { wr(h, RING_RESET_CTL, on(RESET_REQUEST)); ready = waitReg(h, RING_RESET_CTL, RESET_READY, RESET_READY, 700); }
		if (!ready) LOG("g9: not ready for a reset: RESET_CTL %08x, %s", rd(h, RING_RESET_CTL), idle ? "stopped" : "still running");
		if (ready || i) {
			ok = true;
			for (int k = 0; k < 2 && ok; k++) { wr(h, GDRST, GRDOM_RENDER); ok = waitReg(h, GDRST, GRDOM_RENDER, 0, 2000); }
			udelay(h, 50);                              // its state settles only after it says that it's done
		}
		wr(h, RING_RESET_CTL, off(RESET_REQUEST));
	}
	if (!ok) LOG("g9: the reset fails, GDRST %08x", rd(h, GDRST));
	return ok;
}

// ---- the queue
static bool waiting(const G9Space *s) { return s->open && !s->dead && !s->hold && s->issued < s->submitted; }
static void issue(G9 *h, G9Space *s)
{
	const uint64_t to = s->submitted - s->issued > RUN_JOBS ? s->issued + RUN_JOBS : s->submitted;
	regs(s)[CTX_TAIL] = s->tail[to % G9_JOBS];      // nobody else touches the image: the chip saved it before it said that it's done
	s->issued = to;
	barrier();
	h->run = s;
	h->runSince = s->usedAt = now(h);
	h->st.runs++;
	wr(h, RING_ELSP, 0);                                // no second context
	wr(h, RING_ELSP, 0);
	wr(h, RING_ELSP, s->idx + 1);
	wr(h, RING_ELSP, s->ggtt << 12 | DESC_VALID | DESC_FORCE_RESTORE | DESC_64B | DESC_PRIVILEGE);
}
static void retire(G9 *h, G9Space *s)
{
	const uint32_t c = *crumb(h, s);
	while (s->completed < s->issued && (int32_t)(c - (uint32_t)(s->completed + 1)) >= 0) {
		s->good = ++s->completed;
		h->st.jobs++;
		h->runSince = now(h);
	}
}
static bool chipDone(G9 *h)                             // reads the status entries; true: the context that ran is saved and off the engine
{
	volatile uint32_t *p = hwsp(h);
	bool done = false;
	const uint32_t to = p[HWS_CSB_WRITE] & 7;
	if (to >= CSB_ENTRIES) return false;
	barrier();
	while (h->csb != to) {
		const uint32_t at = (h->csb + 1) % CSB_ENTRIES;
		volatile uint32_t *e = p + HWS_CSB + 2 * at;
		if (e[0] == ~0u) break;                         // the pointer was faster than the entry: next time
		const uint32_t what = e[0], who = e[1];
		e[0] = e[1] = ~0u;
		h->csb = at;
		h->st.csb++;
		if (what & (CSB_IDLE_ACTIVE | CSB_PREEMPTED)) continue;
		if (what & (CSB_ACTIVE_IDLE | CSB_COMPLETE) && h->run && who == h->run->idx + 1) done = true;
	}
	return done;
}
static void lose(G9 *h)
{
	h->lost = true;
	LOG("g9: the engine is lost; nothing runs on it until the next start");
	for (G9Space &s : h->space) if (s.open) { s.dead = true; s.completed = s.issued = s.submitted; }
	h->run = nullptr;
}
static void kill(G9 *h, const char *why)                // stops what runs; its client is out, the others go on
{
	G9Space *s = h->run;
	LOG("g9: %s: client %u, job %llu of %llu; ACTHD %08x IPEHR %08x INSTDONE %08x HEAD %08x TAIL %08x fault %08x", why, s->idx, (unsigned long long)s->completed + 1,
	    (unsigned long long)s->issued, rd(h, RING_ACTHD), rd(h, RING_IPEHR), rd(h, RING_INSTDONE), rd(h, RING_HEAD), rd(h, RING_TAIL), rd(h, RING_FAULT));
	if (!reset(h)) { h->stuck = true; lose(h); return; }
	retire(h, s);                                       // what it finished before counts
	s->dead = true;
	s->completed = s->issued = s->submitted;
	h->run = nullptr;
	engineOn(h);
}
static void pump(G9 *h, bool next)
{
	if (!h->up || h->lost) return;
	if (G9Space *s = h->run) {
		const bool done = chipDone(h);
		barrier();
		retire(h, s);
		if (done && s->completed == s->issued) h->run = nullptr;
		else if (done) { h->st.hangs++; kill(h, "a client's ring ended before its work"); }
		else if (now(h) - h->runSince > h->limitNs) { h->st.hangs++; kill(h, "a job doesn't end"); }
	}
	if (h->run || h->lost || !next) return;
	G9Space *best = nullptr;                            // who had it longest ago
	for (G9Space &s : h->space) if (waiting(&s) && (!best || s.usedAt < best->usedAt)) best = &s;
	if (best) issue(h, best);
}
void g9Pump(G9 *h) { pump(h, true); }
bool g9Idle(const G9 *h)
{
	if (h->run) return false;
	for (const G9Space &s : h->space) if (waiting(&s)) return false;
	return true;
}

// Room for so many bytes in one piece at the end of the ring; the rest up to its end is skipped if they don't fit there
static uint32_t *ringRoom(G9Space *s, uint32_t bytes)
{
	const uint32_t head = s->completed ? s->tail[s->completed % G9_JOBS] : 0;      // the chip has read at least up to there
	const bool empty = s->completed == s->submitted;
	uint32_t *r = (uint32_t *)s->ring.cpu;
	const uint32_t free = empty ? RING_BYTES - 64 : (head - s->put - 64) & (RING_BYTES - 1);
	const uint32_t skip = s->put + bytes > RING_BYTES ? RING_BYTES - s->put : 0;
	if (free < bytes + skip || (!empty && ((head - s->put) & (RING_BYTES - 1)) <= 64)) return nullptr;
	if (skip) { memset(r + s->put / 4, 0, skip); s->put = 0; }
	return r + s->put / 4;
}
static int submit(G9 *h, G9Space *s, const G9Batch *b, uint32_t n, uint64_t *seq, uint32_t extra, void (*more)(G9 *, Out &))
{
	if (s->submitted - s->completed >= G9_JOBS - 1) return G9_EFULL;
	Out o = {ringRoom(s, (64 + 6 * n + extra) * 4), 0};
	if (!o.p) return G9_EFULL;
	const uint64_t no = s->submitted + 1;
	invalidate(h, o);
	if (more) more(h, o);
	for (uint32_t i = 0; i < n; i++) {
		o.dw(MI_ARB_ON_OFF | MI_ARB_ENABLE);
		o.dw(MI_BATCH_START | MI_BATCH_PPGTT);
		o.dw((uint32_t)b[i].va);
		o.dw((uint32_t)((uint64_t)((int64_t)(b[i].va << 16) >> 16) >> 32));         // bit 47 repeated above, as Mesa writes it into the same command
		o.dw(MI_ARB_ON_OFF);
		o.dw(MI_NOOP);
	}
	finish(h, s, o, (uint32_t)no);
	if (o.n & 1) o.dw(MI_NOOP);
	s->put = (s->put + o.n * 4) & (RING_BYTES - 1);
	s->tail[no % G9_JOBS] = s->put;
	s->submitted = no;
	if (seq) *seq = no;
	return G9_OK;
}
int g9Submit(G9 *h, G9Space *s, const G9Batch *b, uint32_t n, uint64_t *seq)
{
	if (!h->up || h->lost) return G9_ELOST;
	if (s->dead) return G9_EDEAD;
	if (!n || n > G9_JOB_BATCHES) return G9_EINVAL;
	for (uint32_t i = 0; i < n; i++) { uint64_t va = b[i].va; if (va & 7 || !rangeOk(&va, b[i].bytes)) return G9_EINVAL; }
	const int e = submit(h, s, b, n, seq, 0, nullptr);
	if (!e) g9Pump(h);
	return e;
}

int g9TryQuiesce(G9 *h, G9Space *s)
{
	if (h->stuck) return G9_ELOST;
	if (!s->flush && !s->prune) return G9_OK;
	if (h->up && !h->lost) {
		s->hold = true;
		pump(h, true);                                  // others may go on meanwhile
		if (h->run == s) return G9_EFULL;
		if (h->lost) { s->hold = false; return h->stuck ? G9_ELOST : G9_OK; }
		wr(h, RTCR, 1);                                 // the TLB outlives a job (CVE-2022-0330)
		h->st.tlb++;
		if (!waitReg(h, RTCR, 1, 0, 4000)) {
			LOG("g9: the TLB isn't dropped");
			if (h->run) kill(h, "stopped for a reset");
			else if (!reset(h)) { h->stuck = true; lose(h); }
			else engineOn(h);
			if (h->stuck) { s->hold = false; return G9_ELOST; }
		}
	}
	if (s->prune) pruneTable(h, s, s->top, 3);
	s->flush = s->prune = s->hold = false;
	return G9_OK;
}
bool g9Quiesce(G9 *h, G9Space *s)
{
	int e;
	while ((e = g9TryQuiesce(h, s)) == G9_EFULL) udelay(h, 20);         // ends: a job that doesn't is stopped
	return e == G9_OK;
}

// ---- clients
static void forget(G9 *h, G9Space *s)                   // its memory goes back, unless the chip may still use it
{
	if (h->stuck) { *s = G9Space(); return; }
	if (s->ggtt) for (uint32_t i = 0; i < SPACE_ENTRIES; i++) pte(h, s->ggtt + i, scratchBus(h));
	if (h->awake) ggttFlush(h);
	if (s->top) freeTable(h, s->top, 3);
	G9Mem *const all[] = {&s->ctx, &s->ring, &s->scratch};
	for (G9Mem *m : all) if (m->cpu) h->ops.free(h->ops.ctx, m);
	*s = G9Space();
}
static int setUp(G9 *h, G9Space *s)
{
	const uint32_t idx = (uint32_t)(s - h->space);
	*s = G9Space();
	s->idx = idx;
	if (!h->ops.alloc(h->ops.ctx, G9_CTX_PAGES, &s->ctx) || !h->ops.alloc(h->ops.ctx, G9_RING_PAGES, &s->ring) || !h->ops.alloc(h->ops.ctx, 4, &s->scratch)) return G9_ENOMEM;
	for (int l = 1; l < 4; l++) for (int i = 0; i < 512; i++)
		((uint64_t *)s->scratch.cpu)[l * 512 + i] = scratchEntry(s, l - 1);
	if (!(s->top = newTable(h, s, 3))) return G9_ENOMEM;
	s->ggtt = h->base + FIXED_ENTRIES + idx * SPACE_ENTRIES;
	for (uint32_t i = 0; i < G9_CTX_PAGES; i++) pte(h, s->ggtt + i, s->ctx.bus[i]);
	for (uint32_t i = 0; i < G9_RING_PAGES; i++) pte(h, s->ggtt + G9_CTX_PAGES + 1 + i, s->ring.bus[i]);
	ggttFlush(h);
	if (h->golden.cpu) memcpy((char *)s->ctx.cpu + 4096, h->golden.cpu, (G9_CTX_PAGES - 1) * 4096);
	image(h, s, !h->golden.cpu);
	*crumb(h, s) = 0;
	s->open = true;
	return G9_OK;
}
G9Space *g9Open(G9 *h, int *err)
{
	*err = G9_ELOST;
	if (!h->up || h->lost) return nullptr;
	*err = G9_EFULL;
	for (uint32_t i = 1; i < G9_SPACES; i++) {          // 0 is the kernel's
		G9Space *s = &h->space[i];
		if (s->open) continue;
		if ((*err = setUp(h, s)) == G9_OK) return s;
		forget(h, s);
		return nullptr;
	}
	return nullptr;
}
void g9Close(G9 *h, G9Space *s)
{
	if (!s->open) return;
	s->hold = true;
	const uint64_t since = now(h);
	while (h->up && !h->lost && h->run == s) {
		pump(h, true);
		if (h->run == s && now(h) - since > 200 * MS) { kill(h, "the client is gone"); break; }
		udelay(h, 20);
	}
	forget(h, s);
}

// ---- start and stop
static void contextWorkarounds(G9 *h, Out &o)           // gen9_ctx_workarounds_init and its family's: they live in the context
{
	const uint8_t f = h->chip->family;
	uint32_t r[24][2], n = 0;
	auto add = [&](uint32_t reg, uint32_t v) { r[n][0] = reg; r[n++][1] = v; };
	add(COMMON_SLICE_CHICKEN2, on(1 << 13 | ((f == G9_KBL && !earlyKbl(h)) || f == G9_CFL || f == G9_CML ? 1 << 8 : 0)));      // WaCompressedResourceSamplerPbeMediaNewHashMode, WaToEnableHwFixForPushConstHWBug
	add(HALF_SLICE_CHICKEN7, on(1 << 8 | 1 << 4 | 1 << 2));     // the same; WaEnableYV12BugFixInHalfSliceChicken7, WaEnableSamplerGPGPUPreemptionSupport
	add(ROW_CHICKEN, on(1 << 15 | 1 << 8));             // WaClearFlowControlGpgpuContextSave, WaDisablePartialInstShootdown
	add(CACHE_MODE_1, on(1 << 6 | 1 << 1));             // Wa4x4STCOptimizationDisable, WaDisablePartialResolveInVc
	add(HALF_SLICE_CHICKEN5, off(1 << 3));              // WaCcsTlbPrefetchDisable
	add(HDC_CHICKEN0, on(1 << 5 | 1 << 15 | 1 << 4));   // WaForceContextSaveRestoreNonCoherent, WaForceEnableNonCoherent
	add(HALF_SLICE_CHICKEN3, on(1 << 1));               // WaDisableSamplerPowerBypassForSOPingPong
	add(HALF_SLICE_CHICKEN2, on(1 << 13));              // WaDisableSTUnitPowerOptimization
	add(CS_CHICKEN1, field(1 << 2 | 1 << 1 | 1, 1 << 2));       // interrupted between commands only, unless the client allows more
	if (f != G9_SKL) add(HALF_SLICE_CHICKEN1, on(1 << 4));      // WaDisableSbeCacheDispatchPortSharing
	else {                                              // skl_tune_iz_hashing: a subslice with 7 units instead of 8 gets less of the depth work
		uint32_t v = 0;
		for (uint32_t s = 0; s < 3; s++) if (h->slices >> s & 1) {
			const uint32_t dis = rd(h, EU_DISABLE0 + 4 * s);
			uint32_t seven = 0;
			for (uint32_t i = 0; i < 4; i++) if (h->subslices >> i & 1 && __builtin_popcount(dis >> (8 * i) & 0xff) == 1) seven |= 1u << i;
			if (__builtin_popcount(seven) == 1) v |= (3 - (uint32_t)__builtin_ctz(seven)) << (2 * s);
		}
		if (v) add(GT_MODE, field(0x3f, v));
	}
	invalidate(h, o);
	o.lri(r, n);
	invalidate(h, o);
	// and a complete, harmless 3D state: a context without one may hang when it is saved
	o.dw(MI_BATCH_START);
	o.dw(fixedAddr(h, P_STATE));
	o.dw(0);
	o.dw(MI_NOOP);
}
static int firstContext(G9 *h)                          // the chip itself makes the image from which all others start
{
	G9Space *k = &h->space[0];
	uint32_t *b = fixedCpu(h, P_STATE);
	static_assert(sizeof kG9State <= 4096, "one page");
	memcpy(b, kG9State, sizeof kG9State);
	for (uint32_t r : kG9StateRelocs) b[r / 4] += fixedAddr(h, P_STATE);
	int e = setUp(h, k);
	if (e) return e;
	if ((e = submit(h, k, nullptr, 0, nullptr, 128, contextWorkarounds))) return e;
	h->limitNs = 500 * MS;
	for (g9Pump(h); h->run; g9Pump(h)) udelay(h, 20);
	if (h->lost || k->dead || k->good != 1) return G9_ELOST;
	if (!h->ops.alloc(h->ops.ctx, G9_CTX_PAGES - 1, &h->golden)) return G9_ENOMEM;
	memcpy(h->golden.cpu, (char *)k->ctx.cpu + 4096, (G9_CTX_PAGES - 1) * 4096);
	regs(k)[CTX_CONTROL] = on(CTRL_NO_SYNC_SWITCH) | off(CTRL_RESTORE_INHIBIT | CTRL_SAVE_INHIBIT | CTRL_RS_ENABLE);
	return G9_OK;
}
int g9Start(G9 *h, const G9Ops *ops, const G9Config *cfg)
{
	h->ops = *ops;
	h->cfg = *cfg;
	if (!(h->chip = g9Probe(cfg->device))) return G9_EINVAL;
	h->base = cfg->border + G9_GUARD;
	if (h->base >= cfg->ggttEntries || cfg->ggttEntries - h->base < entries()) { LOG("g9: no room in the GGTT: %u entries, the display has %u", cfg->ggttEntries, cfg->border); return G9_EINVAL; }
	if (!forcewake(h, true)) { LOG("g9: the chip doesn't wake up"); forcewake(h, false); return G9_ELOST; }
	const uint32_t fuse = rd(h, FUSE2), dis = rd(h, EU_DISABLE0);
	h->slices = fuse >> 25 & 7;
	h->subslices = ~(fuse >> 20) & 15;
	if (fuse == ~0u || !h->slices || !h->subslices) { LOG("g9: FUSE2 %08x makes no sense: hands off", fuse); forcewake(h, false); return G9_EINVAL; }
	for (uint32_t s = 0; s < 3; s++) if (h->slices >> s & 1) for (uint32_t i = 0; i < 4; i++)
		if (h->subslices >> i & 1) h->eus += 8 - (uint32_t)__builtin_popcount(rd(h, EU_DISABLE0 + 4 * s) >> (8 * i) & 0xff);
	LOG("g9: %s (8086:%04x rev %u): slices %x, subslices %x, %u units (FUSE2 %08x, EU_DISABLE0 %08x)", h->chip->name, cfg->device, cfg->revision, h->slices, h->subslices, h->eus, fuse, dis);

	int e = G9_ENOMEM;
	if (h->ops.alloc(h->ops.ctx, FIXED_PAGES, &h->fixed)) {
		for (uint32_t i = 0; i < entries(); i++) pte(h, h->base + i, i < FIXED_PAGES ? h->fixed.bus[i] : scratchBus(h));
		h->up = true;
		e = G9_ELOST;
		if (reset(h)) {                                 // whatever the firmware or another driver left
			ggttFlush(h);
			engineOn(h);
			waBatch(h);
			e = firstContext(h);
		} else h->stuck = true;
	}
	h->limitNs = 3000 * MS;
	if (e) { LOG("g9: not started: %d", e); g9Stop(h); return e; }
	return G9_OK;
}
void g9Stop(G9 *h)
{
	if (h->up && !h->stuck) {
		if (h->run) for (const uint64_t end = now(h) + 200 * MS; h->run && !h->lost && now(h) < end;) { pump(h, false); udelay(h, 20); }
		if (!reset(h)) h->stuck = true;
		else { wr(h, RING_HWS_PGA, 0); wr(h, RING_MODE, off(RUN_LIST_ENABLE)); }
	}
	h->run = nullptr;
	for (G9Space &s : h->space) if (s.open || s.ctx.cpu) forget(h, &s);
	if (!h->stuck && h->fixed.cpu) {
		for (uint32_t i = 0; i < entries(); i++) h->ops.wrPte(h->ops.ctx, h->base + i, 0);
		if (h->awake) ggttFlush(h);
		if (h->golden.cpu) h->ops.free(h->ops.ctx, &h->golden);
		h->ops.free(h->ops.ctx, &h->fixed);
	}
	if (h->awake) forcewake(h, false);
	h->fixed = h->golden = G9Mem();
	h->up = false;
}
uint32_t g9Leftovers(G9 *h)
{
	uint32_t n = 0;
	for (uint32_t c = 0; c < G9_SPACES; c++) if (!h->space[c].open)
		for (uint32_t i = 0; i < SPACE_ENTRIES; i++) n += h->ops.rdPte(h->ops.ctx, h->base + FIXED_ENTRIES + c * SPACE_ENTRIES + i) != (scratchBus(h) | PTE_PRESENT);
	return n;
}
