// A Gen9 render engine for g9's host tests: forcewake, GGTT, execlists, context images, 4 level page tables with a TLB,
// the command streamer and reset. Written from i915 (intel_lrc.c, intel_execlists_submission.c, gen8_engine_cs.c,
// gen8_ppgtt.c, intel_reset.c, intel_uncore.c, *_regs.h), not from the driver. It is strict where the real chip is only
// unreliable: what must not happen counts as a violation. Lines marked GUESS are not settled by i915.
// SPDX-License-Identifier: MIT
#pragma once
#include "../g9.h"
#include <map>
#include <vector>
#include <deque>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>

namespace simreg {
enum : uint32_t {
	// forcewake: request (masked) and acknowledge
	FW_RENDER = 0xa278, FW_RENDER_ACK = 0xd84, FW_GT = 0xa188, FW_GT_ACK = 0x130044, FW_MEDIA = 0xa270, FW_MEDIA_ACK = 0xd88,
	// render engine
	TAIL = 0x2030, HEAD = 0x2034, START = 0x2038, CTL = 0x203c, IPEHR = 0x2068, INSTDONE = 0x206c, ACTHD = 0x2074,
	HWS_PGA = 0x2080, MI_MODE = 0x209c, INSTPM = 0x20c0, RESET_CTL = 0x20d0, ELSP = 0x2230, CTX_CONTROL = 0x2244,
	PDP0_LDW = 0x2270, PDP0_UDW = 0x2274, MODE = 0x229c, TIMESTAMP = 0x2358, CSB_BUF = 0x2370, CSB_PTR = 0x23a0,
	NONPRIV = 0x24d0, CS_CHICKEN1 = 0x2580, GPR = 0x2600, RPCS = 0x20c8,
	// elsewhere
	RTCR = 0x4260, L3CNTL = 0x7034, FUSE2 = 0x9120, EU_DISABLE = 0x9134, GDRST = 0x941c, LNCFCMOCS = 0xb020, MOCS = 0xc800,
	GT_ISR = 0x44300, GT_IMR = 0x44304, GT_IIR = 0x44308, GT_IER = 0x4430c, GFX_FLSH = 0x101008,
};
enum : uint32_t { STOP_RING = 1 << 8, MODE_IDLE = 1 << 9, RUN_LIST = 1 << 15, RESET_REQUEST = 1, RESET_READY = 2, GRDOM_RENDER = 2 };
enum : uint32_t { CSB_IDLE_ACTIVE = 1, CSB_PREEMPTED = 2, CSB_ELEMENT_SWITCH = 4, CSB_ACTIVE_IDLE = 8, CSB_COMPLETE = 16, CSB_LITE = 1 << 15 };
enum : uint32_t {
	PC_DEPTH_FLUSH = 1, PC_VF_INV = 1 << 4, PC_NOTIFY = 1 << 8, PC_TLB_INV = 1 << 18, PC_CS_STALL = 1 << 20,
	PC_INDEX = 1 << 21, PC_MMIO = 1 << 23, PC_GGTT = 1 << 24, PC_FLUSH_L3 = 1 << 27,
};
enum { CSB_ENTRIES = 6, HWS_CSB = 0x10, HWS_CSB_WRITE = 0x1f, CTX_PAGES = 22 };

// The register state page as gen9_rcs_offsets lays it out: where each MI_LOAD_REGISTER_IMM starts and its registers.
struct Block { uint32_t at, n; bool posted; uint16_t reg[44]; };
static const Block kImage[4] = {
	{ 1, 14, true, { 0x244, 0x34, 0x30, 0x38, 0x3c, 0x168, 0x140, 0x110, 0x11c, 0x114, 0x118, 0x1c0, 0x1c4, 0x1c8 } },
	{ 33, 9, true, { 0x3a8, 0x28c, 0x288, 0x284, 0x280, 0x27c, 0x278, 0x274, 0x270 } },
	{ 65, 1, false, { 0xc8 } },
	{ 81, 44, true, { 0x28, 0x9c, 0xc0, 0x178, 0x17c, 0x358, 0x170, 0x150, 0x154, 0x158, 0x41c,
		0x600, 0x604, 0x608, 0x60c, 0x610, 0x614, 0x618, 0x61c, 0x620, 0x624, 0x628, 0x62c, 0x630, 0x634, 0x638, 0x63c,
		0x640, 0x644, 0x648, 0x64c, 0x650, 0x654, 0x658, 0x65c, 0x660, 0x664, 0x668, 0x66c, 0x670, 0x674, 0x678, 0x67c, 0x68 } },
};
// The rest of the engine's state (page 2 of the image): a token with a few real registers. GUESS: which page they really
// live in; nobody but the chip reads it.
static const uint32_t kToken[] = { 0x7004, 0x7014, 0x7300, 0x7304, 0xe100, 0xe180, 0xe194, 0x2580, 0x7034, 0xb118 };
enum { TOKEN_MAGIC = 0x39c0de00, TOKEN_GOLDEN = 1 };
}

struct G9Sim {
	// knobs
	bool verbose = false, resetWorks = true, readyWorks = true, wakes = true;
	uint64_t slowNs = 0, csbDelayNs = 0;
	uint32_t border = 65536, ggttEntries = 1u << 20;    // the first border + G9_GUARD entries are the display's
	uint16_t device = 0x1912;                       // for config()
	// results
	int violations = 0, privileged = 0, allocs = 0, heaps = 0, roWrites = 0;
	int userBatches = 0, goldenBatches = 0;         // client batches started; GGTT batches with 3D commands that ran
	int coldBatches = 0;                            // client batches in a context whose state no golden batch ever set up
	std::map<uint32_t, uint32_t> reg;
	std::vector<uint64_t> gtt;
	std::map<uint64_t, uint8_t *> mem;              // bus page -> host page

	enum Src { RING, BATCH_GG, BATCH_PP, INDIRECT };
	struct Elem { uint32_t lrca = 0, id = 0; bool valid = false; };
	struct Tr { uint64_t page; bool rw; };
	struct Event { uint64_t due; uint32_t status, id; };

	std::map<uint32_t, uint64_t> gtlb;              // GGTT entries the chip has read
	std::map<uint64_t, Tr> tlb;                     // va page -> translation
	std::map<void *, G9Mem> live;
	std::map<void *, size_t> heap;
	std::deque<Event> events;
	std::map<uint32_t, uint64_t> ackAt;             // forcewake request -> when its acknowledge follows
	Elem cur, next, pend[2];
	uint32_t elsp[4], elspN = 0;
	bool havePend = false, dead = false, inhibit = false, golden = false, arbOn = true, nullPC = false, pristine = false, ggHas3d = false;
	Src src = RING;
	uint64_t bb = 0, indAt = 0, indEnd = 0, pml4 = 0, residueOwner = 0;
	uint64_t nextBus = 0x200000000ull, t = 0, busyUntil = 0, rtcrAt = 0;
	uint32_t junk[1024];

	G9Sim() : gtt(1u << 20, 0)
	{
		reg[simreg::FUSE2] = 1u << 25 | 8u << 20;       // GT2: slice 0; subslice 3 of 4 fused off
		reg[simreg::EU_DISABLE] = 0xff000000;
		reg[simreg::EU_DISABLE + 4] = reg[simreg::EU_DISABLE + 8] = 0xffffffff;
		reg[simreg::GT_IMR] = 0xffffffff;
		reg[simreg::CSB_PTR] = 0x0707;
	}
	~G9Sim()
	{
		for (auto &m : live) { ::free(m.second.cpu); delete[] m.second.bus; }
		for (auto &h : heap) ::free(h.first);
	}
	G9Config config() const { G9Config c; c.device = device; c.revision = 6; c.ggttEntries = ggttEntries; c.border = border; return c; }
	void bad(const char *w) { violations++; printf("  violation: %s\n", w); }
	void say(const char *f, ...) __attribute__((format(printf, 2, 3)))
	{
		if (!verbose) return;
		va_list a; va_start(a, f); printf("  sim: "); vprintf(f, a); puts(""); va_end(a);
	}

	// ---- memory ----
	uint32_t *bus(uint64_t a)
	{
		auto i = mem.find(a & ~0xfffull);
		if (i == mem.end()) { bad("bus access outside live memory"); memset(junk, 0, sizeof junk); return junk; }
		return (uint32_t *)(i->second + (a & 0xffc));
	}
	uint32_t *gg(uint64_t a)
	{
		uint64_t n = a >> 12;
		if (n >= ggttEntries) { bad("GGTT address out of range"); return junk; }
		auto i = gtlb.find((uint32_t)n);
		uint64_t e = i != gtlb.end() ? i->second : gtt[n];
		if (!(e & 1)) { bad("GGTT access through a non-present entry"); return junk; }
		if (e != gtt[n]) bad("stale GGTT entry used: changed without GFX_FLSH_CNTL");
		gtlb[(uint32_t)n] = e;
		return bus((e & 0x7ffffff000ull) | (a & 0xfff));
	}
	// nullptr: nothing to read or write there (no translation, or a write to a read-only page, which is dropped)
	uint32_t *pp(uint64_t va, bool write)
	{
		uint64_t top = va >> 47;
		if (top != 0 && top != 0x1ffff) { bad("PPGTT address not canonical"); return nullptr; }
		va &= (1ull << 48) - 1;
		auto i = tlb.find(va >> 12);
		if (i == tlb.end()) {
			uint64_t table = pml4; bool rw = true;
			for (int l = 3; l >= 0; l--) {
				uint32_t *p = bus(table + (va >> (12 + 9 * l) & 511) * 8);
				uint64_t e = p[0] | (uint64_t)p[1] << 32;
				if (!(e & 1)) { bad("PPGTT entry not present"); return nullptr; }
				// present, RW, PWT, PCD; bit 7 is PAT in a PTE but a large page higher up
				if (e & ~(0x7ffffff000ull | (l ? 0x1bull : 0x9bull))) bad("reserved bits in a PPGTT entry");
				rw = rw && (e & 2);
				table = e & 0x7ffffff000ull;
			}
			i = tlb.emplace(va >> 12, Tr{table, rw}).first;
		}
		if (write && !i->second.rw) { roWrites++; return nullptr; }
		return bus(i->second.page | (va & 0xfff));
	}

	// ---- registers ----
	static bool masked(uint32_t r)
	{
		switch (r) {
		case 0x209c: case 0x20c0: case 0x20d0: case 0x20e0: case 0x20e4: case 0x2244: case 0x229c: case 0x2580: case 0x7000:
		case 0x7004: case 0x7008: case 0x7014: case 0x7300: case 0x7304: case 0xe100: case 0xe180: case 0xe184: case 0xe188:
		case 0xe194: case 0xe48c: case 0xe49c: case 0xe4f0: case 0xe4f4: return true;
		}
		return false;
	}
	void set(uint32_t r, uint32_t v)                    // a write that reached the register, from the CPU or the streamer
	{
		if (masked(r)) v = (reg[r] & 0xffff & ~(v >> 16)) | (v & v >> 16 & 0xffff);
		reg[r] = v;
	}
	// __gen9_fw_ranges: bit 0 render, 1 GT, 2 media
	static int domains(uint32_t r)
	{
		static const struct { uint32_t to; int d; } T[] = {
			{0xaff, 2}, {0x1fff, 0}, {0x26ff, 1}, {0x2fff, 2}, {0x3fff, 1}, {0x51ff, 2}, {0x7fff, 1}, {0x812f, 2}, {0x813f, 4}, {0x815f, 1},
			{0x82ff, 2}, {0x84ff, 1}, {0x87ff, 2}, {0x89ff, 4}, {0x8bff, 2}, {0x8cff, 1}, {0x93ff, 2}, {0x97ff, 5}, {0xafff, 2}, {0xb47f, 1},
			{0xcfff, 2}, {0xd7ff, 4}, {0xdfff, 2}, {0xe8ff, 1}, {0x11fff, 2}, {0x13fff, 4}, {0x19fff, 2}, {0x1e9ff, 4}, {0x243ff, 2},
			{0x247ff, 1}, {0x2ffff, 2}, {0x3ffff, 4}};
		for (auto &e : T) if (r <= e.to) return e.d;
		return 0;
	}
	bool awake(uint32_t req) { return (reg[req] & 0xffff) && ackAt.count(req) && t >= ackAt[req]; }
	void need(uint32_t r, const char *what)
	{
		// GDRST sits in a render+media range of the table, but i915 says it is not in a power well (gen6_hw_domain_reset)
		if (r == simreg::GDRST) return;
		int d = domains(r);
		if ((d & 1 && !awake(simreg::FW_RENDER)) || (d & 2 && !awake(simreg::FW_GT)) || (d & 4 && !awake(simreg::FW_MEDIA))) {
			char b[96]; snprintf(b, sizeof b, "register %#x %s without forcewake", r, what); bad(b);
		}
	}
	bool engineIdle() { return !dead && (!cur.valid || (reg[simreg::MI_MODE] & simreg::STOP_RING)); }
	uint32_t rd(uint32_t r)
	{
		using namespace simreg;
		if (r >= 0x200000) { bad("read beyond the register BAR"); return ~0u; }
		for (int i = 0; i < 4; i++) step();
		if (r == FW_RENDER_ACK) return awake(FW_RENDER) ? reg[FW_RENDER] & 0xffff : 0;
		if (r == FW_GT_ACK) return awake(FW_GT) ? reg[FW_GT] & 0xffff : 0;
		if (r == FW_MEDIA_ACK) return awake(FW_MEDIA) ? reg[FW_MEDIA] & 0xffff : 0;
		need(r, "read");
		if (r == MI_MODE) return (reg[r] & ~MODE_IDLE) | (engineIdle() ? (uint32_t)MODE_IDLE : 0);
		if (r == TIMESTAMP) return (uint32_t)(t * 12 / 1000);
		if (r == INSTDONE) return ~1u;
		return reg.count(r) ? reg[r] : 0;
	}
	void wr(uint32_t r, uint32_t v)
	{
		using namespace simreg;
		say("wr %#x = %#x", r, v);
		if (r >= 0x200000) { bad("write beyond the register BAR"); return; }
		if (r == FW_RENDER || r == FW_GT || r == FW_MEDIA) {
			if (!(v >> 16)) bad("forcewake request without mask bits");
			uint32_t now = (reg[r] & ~(v >> 16)) | (v & v >> 16 & 0xffff);
			if (now && !reg[r] && wakes) ackAt[r] = t + 400;
			if (!now) ackAt.erase(r);
			reg[r] = now;
			return;
		}
		need(r, "written");
		if (r >= 0x40000 && r < 0x80000) {
			if (r < GT_ISR || r > GT_IER) { bad("wrote a display register"); return; }
			if (r == GT_IIR) reg[r] &= ~v; else if (r != GT_ISR) reg[r] = v;
			return;
		}
		if (r == GFX_FLSH) { if (v & 1) gtlb.clear(); return; }
		if (r == GDRST) { reset(v); return; }
		if (r == RTCR) { if (v & 1) { reg[r] = 1; rtcrAt = t + 2000; } return; }
		if (r == ELSP) {
			elsp[elspN++] = v;
			if (elspN == 4) { elspN = 0; submit(); }
			return;
		}
		if (r == RESET_CTL) {
			set(r, v);
			reg[r] &= ~RESET_READY;
			if (reg[r] & RESET_REQUEST && readyWorks) reg[r] |= RESET_READY;
			return;
		}
		if (r == CSB_PTR) { uint32_t m = v >> 16; reg[r] = (reg[r] & ~m) | (v & m); return; }
		if (r == TAIL || r == HEAD || r == START || r == CTL || (r >= PDP0_LDW && r < PDP0_LDW + 32)) bad("ring or PDP register written by hand under execlists");
		if (r == HWS_PGA && v & 0xfff) bad("status page not aligned");
		set(r, v);
	}
	void reset(uint32_t v)
	{
		using namespace simreg;
		if (v != GRDOM_RENDER) { bad("reset of more than the render engine"); if (!(v & GRDOM_RENDER)) return; }
		// pristine: i915 writes GDRST twice in a row; the second finds STOP_RING already gone
		if (!pristine && (!(reg[MI_MODE] & STOP_RING) || !(reg[RESET_CTL] & RESET_READY))) bad("render reset without STOP_RING and the ready handshake");
		if (!resetWorks) { reg[GDRST] = v; return; }
		reg[GDRST] = 0;
		for (auto i = reg.begin(); i != reg.end();) {
			uint32_t r = i->first;
			bool gone = (r >= 0x2000 && r < 0x3000) || (r < 0x40000 && domains(r) == 1) || (r >= 0x4000 && r < 0x5000) || (r >= MOCS && r < MOCS + 0x100);
			if (gone) i = reg.erase(i); else ++i;
		}
		reg[CSB_PTR] = 0x0707;                          // the next entry written is 0
		cur = next = Elem(); havePend = false; dead = false; elspN = 0; events.clear(); tlb.clear(); busyUntil = 0; rtcrAt = 0;
		src = RING; arbOn = true; golden = false; inhibit = false; pristine = true;
	}

	// ---- execlists ----
	void irq(uint32_t bit) { if (!(reg[simreg::GT_IMR] & bit)) reg[simreg::GT_IIR] |= bit; }
	void event(uint32_t status, uint32_t id) { events.push_back({t + csbDelayNs, status, id}); }
	void deliver()
	{
		using namespace simreg;
		while (!events.empty() && t >= events.front().due) {
			Event e = events.front(); events.pop_front();
			uint32_t w = reg[CSB_PTR] & 7, i = w >= CSB_ENTRIES - 1 ? 0 : w + 1;
			reg[CSB_PTR] = (reg[CSB_PTR] & ~7u) | i;
			reg[CSB_BUF + i * 8] = e.status; reg[CSB_BUF + i * 8 + 4] = e.id;
			uint32_t *h = gg(reg[HWS_PGA]);
			if (h != junk) { h[HWS_CSB + 2 * i] = e.status; h[HWS_CSB + 2 * i + 1] = e.id; h[HWS_CSB_WRITE] = i; }
			irq(1 << 8);                                // GT_CONTEXT_SWITCH_INTERRUPT
			say("csb[%u] = %#x id %u", i, e.status, e.id);
		}
	}
	Elem decode(uint32_t hi, uint32_t lo)
	{
		Elem e;
		if (!hi && !lo) return e;
		if (!(lo & 1)) { bad("descriptor without the valid bit"); return e; }
		if ((lo >> 3 & 3) != 3) { bad("descriptor not in 64-bit legacy addressing mode"); return e; }
		if (!(lo & 0x100)) bad("descriptor without the privilege bit i915 always sets");
		if (lo & 0xec0) bad("reserved bits in the descriptor");
		if (!hi || hi >> 21) bad("bad context id");
		e.lrca = lo & ~0xfffu; e.id = hi; e.valid = true;
		for (int i = 0; i < simreg::CTX_PAGES; i++) {
			uint64_t n = (e.lrca >> 12) + i;
			if (n >= ggttEntries || !(gtt[n] & 1)) { bad("context image not all in the GGTT"); e.valid = false; break; }
		}
		return e;
	}
	void submit()
	{
		using namespace simreg;
		if (!(reg[MODE] & RUN_LIST)) { bad("ELSP written without run list mode"); return; }
		if (!reg[HWS_PGA]) { bad("ELSP written without a status page"); return; }
		if (reg[MI_MODE] & STOP_RING) bad("ELSP written while the ring is stopped");
		if (reg[RESET_CTL] & RESET_REQUEST) bad("ELSP written during a reset request");
		Elem a = decode(elsp[2], elsp[3]), b = decode(elsp[0], elsp[1]);
		if (!a.valid) { bad("no usable first element in ELSP"); return; }
		if (b.valid && (b.lrca == a.lrca || b.id == a.id)) bad("the same context in both ELSP elements");
		pristine = false;
		if (dead) return;
		if (havePend) { bad("ELSP written again before the last one was taken"); }
		if (!cur.valid) { event(CSB_IDLE_ACTIVE, a.id); next = b; load(a); return; }
		// GUESS: the chip recognises a lite restore by address and id together
		if (a.lrca == cur.lrca && a.id == cur.id) { havePend = false; next = b; liteRestore(); event(CSB_PREEMPTED | CSB_LITE, a.id); return; }
		pend[0] = a; pend[1] = b; havePend = true;      // taken at the next arbitration point
	}
	void preempt()
	{
		uint32_t old = cur.id;
		save();
		havePend = false; next = pend[1];
		event(simreg::CSB_PREEMPTED, old);
		load(pend[0]);
	}
	void complete()
	{
		using namespace simreg;
		uint32_t old = cur.id;
		save();                                         // before the event that says so
		cur.valid = false;
		if (havePend) {
			havePend = false; next = pend[1];
			event(CSB_ACTIVE_IDLE | CSB_COMPLETE, old); event(CSB_IDLE_ACTIVE, pend[0].id);
			load(pend[0]);
		} else if (next.valid) {
			event(CSB_ELEMENT_SWITCH | CSB_COMPLETE, old);
			Elem n = next; next = Elem(); load(n);
		} else event(CSB_ACTIVE_IDLE | CSB_COMPLETE, old);
	}

	// ---- context image ----
	uint32_t *state(uint32_t dw) { return gg(cur.lrca + 4096 + dw * 4); }
	uint32_t ringBytes() { return (reg[simreg::CTL] & 0x1ff000) + 4096; }
	void checkTail()
	{
		using namespace simreg;
		uint32_t h = reg[HEAD], tl = reg[TAIL];
		if (tl & 7) bad("ring tail not qword aligned");
		if (tl >= ringBytes() || h >= ringBytes()) { bad("ring head or tail outside the ring"); reg[TAIL] = reg[HEAD] = 0; }
		else if (tl < h && tl / 64 == h / 64) bad("ring tail wrapped into the head's cacheline");
	}
	bool checkLayout()
	{
		using namespace simreg;
		uint32_t dw = 0;
		char m[96];
		for (const Block &b : kImage) {
			for (; dw < b.at; dw++) if (*state(dw)) { snprintf(m, sizeof m, "context image: dword %u should be MI_NOOP", dw); bad(m); return false; }
			uint32_t head = 0x22u << 23 | (b.posted ? 1u << 12 : 0) | (2 * b.n - 1);
			if (*state(dw) != head) { snprintf(m, sizeof m, "context image: LRI header at dword %u is %#x, not %#x", dw, *state(dw), head); bad(m); return false; }
			dw++;
			for (uint32_t i = 0; i < b.n; i++, dw += 2)
				if (*state(dw) != 0x2000u + b.reg[i]) { snprintf(m, sizeof m, "context image: dword %u is register %#x, not %#x", dw, *state(dw), 0x2000 + b.reg[i]); bad(m); return false; }
		}
		uint32_t end = *state(dw);                      // set_offsets closes a fresh image with a batch end
		if (end && end != 0x0au << 23) { bad("context image: rubbish after the last register"); return false; }
		return true;
	}
	uint32_t imageValue(int block, uint32_t i) { return *state(simreg::kImage[block].at + 2 + 2 * i); }
	void loadBlock(int k)
	{
		using namespace simreg;
		for (uint32_t i = 0; i < kImage[k].n; i++) {
			uint32_t r = 0x2000 + kImage[k].reg[i], v = imageValue(k, i);
			if (r == CTX_CONTROL || r == MI_MODE || r == INSTPM) set(r, v); else reg[r] = v;
		}
	}
	void load(Elem e)
	{
		using namespace simreg;
		cur = e; src = RING; arbOn = true; nullPC = false; busyUntil = 0;
		tlb.clear();
		if (!checkLayout()) { dead = true; return; }
		uint32_t cc = imageValue(0, 0);
		if (!(cc >> 16 & 1)) bad("CONTEXT_CONTROL does not say (mask bit) whether to restore");
		if (!(cc & cc >> 16 & 8)) bad("CONTEXT_CONTROL without inhibit-synchronous-context-switch");
		if (cc & cc >> 16 & 4) bad("CONTEXT_CONTROL inhibits the save");
		inhibit = cc & cc >> 16 & 1;
		loadBlock(0); loadBlock(1); loadBlock(2);
		golden = false;
		// GUESS: restore inhibit leaves out everything from the third LRI block of the register page on
		if (!inhibit) {
			loadBlock(3);
			uint32_t *tok = gg(cur.lrca + 8192);
			if ((tok[0] & ~0xffu) != TOKEN_MAGIC) bad("restoring a context image the chip never saved");
			else {
				golden = tok[0] & TOKEN_GOLDEN;
				for (size_t i = 0; i < sizeof kToken / 4; i++) reg[kToken[i]] = tok[1 + i];
			}
		}
		reg[HEAD] &= 0x1ffffc;
		if (!(reg[CTL] & 1)) { bad("context with its ring disabled"); dead = true; return; }
		if (reg[START] & 0xfff) bad("ring start not aligned");
		checkTail();
		pml4 = ((uint64_t)reg[PDP0_UDW] << 32 | reg[PDP0_LDW]);
		if (!pml4 || pml4 & 0xfff) { bad("bad PML4 address"); dead = true; return; }
		uint32_t rpcs = reg[RPCS];
		if (rpcs && (!(rpcs >> 31) || (rpcs & 15) > (rpcs >> 4 & 15) || (rpcs >> 4 & 15) > 8)) bad("bad R_PWR_CLK_STATE");
		if (reg[0x21c0] & 1) bad("per context batch: gen9 uses none, not modelled");
		uint32_t ind = reg[0x21c4];
		if (ind) {
			if (reg[0x21c8] != 0x26u << 6) bad("indirect context offset is not gen9's 0x26 << 6");
			if (!(ind & 0x3f)) bad("indirect context batch of no size");
			indAt = ind & ~0x3fu; indEnd = indAt + (ind & 0x3f) * 64;
			if (indAt < indEnd) src = INDIRECT;
		}
		say("loaded context %u at %#x%s", cur.id, cur.lrca, inhibit ? " (restore inhibit)" : "");
	}
	void liteRestore()                                  // only the tail is sampled again
	{
		using namespace simreg;
		if (!checkLayout()) { dead = true; return; }
		uint32_t old = reg[TAIL], v = imageValue(0, 2);
		reg[TAIL] = v;
		if ((v - old) % ringBytes() > ringBytes() / 2) bad("lite restore moves the tail backwards");
		checkTail();
	}
	void save()
	{
		using namespace simreg;
		if (!cur.valid) return;
		for (int k = 0; k < 4; k++)
			for (uint32_t i = 0; i < kImage[k].n; i++) {
				uint32_t r = 0x2000 + kImage[k].reg[i], v = reg[r];
				// GUESS: the mask bits the chip puts into saved masked registers
				if (r == CTX_CONTROL) v = 0x00090008;
				if (r == MI_MODE) v = (v & 0xffff & ~MODE_IDLE) | STOP_RING << 16;
				*state(kImage[k].at + 2 + 2 * i) = v;
			}
		uint32_t *tok = gg(cur.lrca + 8192);
		tok[0] = TOKEN_MAGIC | (golden ? TOKEN_GOLDEN : 0);
		for (size_t i = 0; i < sizeof kToken / 4; i++) tok[1 + i] = reg[kToken[i]];
	}

	// ---- command streamer ----
	uint32_t fetch()
	{
		using namespace simreg;
		uint32_t v = 0;
		if (src == RING) {
			if (reg[HEAD] == reg[TAIL]) { bad("a command in the ring runs past the tail"); return 0; }
			v = *gg(reg[START] + reg[HEAD]);
			reg[HEAD] = (reg[HEAD] + 4) % ringBytes();
		} else if (src == INDIRECT) {
			if (indAt >= indEnd) { bad("a command runs past the indirect context batch"); return 0; }
			v = *gg(indAt); indAt += 4;
		} else if (src == BATCH_GG) { v = *gg(bb); bb += 4; }
		else { uint32_t *p = pp(bb, false); if (!p) dead = true; else v = *p; bb += 4; }
		return v;
	}
	uint64_t fetch64() { uint64_t lo = fetch(); return lo | (uint64_t)fetch() << 32; }
	void hang(uint32_t c) { dead = true; printf("  sim: unknown command %08x, engine hung\n", c); }
	// may a client's batch write this register?
	bool userReg(uint32_t r)
	{
		using namespace simreg;
		if ((r >= GPR && r < GPR + 0x80) || r == TIMESTAMP || r == L3CNTL || (r >= 0x2400 && r <= 0x2440)) return true;
		for (int i = 0; i < 12; i++) {
			uint32_t s = reg[NONPRIV + 4 * i], a = s & 0x03fffffc, n = 1;
			if (device >> 8 == 0x3e || device >> 8 == 0x9b) {   // range and access fields are CFL+
				n = 1u << 2 * (s & 3);
				if ((s >> 28 & 3) == 1 || (s >> 28 & 3) == 3) continue;
			}
			if (a && r >= a && r < a + 4 * n) return true;
		}
		return false;
	}
	void store(uint64_t a, bool global, uint32_t v)
	{
		if (a & 3) bad("store to an unaligned address");
		uint32_t *p = global ? gg(a) : pp(a, true);
		if (p) *p = v;
	}
	void pipeControl(uint32_t c)
	{
		using namespace simreg;
		if ((c & 0xff) != 4) { bad("PIPE_CONTROL that isn't 6 dwords"); hang(c); return; }
		uint32_t f = fetch(); uint64_t a = fetch64(), data = fetch64();
		bool user = src == BATCH_PP;
		if (f & PC_TLB_INV) { if (!(f & PC_CS_STALL)) bad("TLB invalidate without CS stall"); tlb.clear(); }
		if (f & PC_VF_INV && !nullPC) bad("VF cache invalidate without an empty PIPE_CONTROL before it");
		// i915 itself flushes the data cache between the two on early Kaby Lake (gen8_emit_flush_rcs): other PIPE_CONTROLs may stand between them
		nullPC = (!f && !a && !data) || (nullPC && !(f & PC_VF_INV));
		// GUESS: the chip's scratch of the last context goes only with this command, in the indirect context batch
		if (src == INDIRECT && f & PC_FLUSH_L3 && f & PC_CS_STALL) residueOwner = 0;
		if (f & PC_NOTIFY) irq(1);
		uint32_t op = f >> 14 & 3;
		if (f & PC_MMIO) { if (user) privileged++; else set((uint32_t)a & 0x7ffffc, (uint32_t)data); return; }
		if (!op) return;
		if (op == 2) return;                            // depth count: nothing is drawn
		if (op == 3) data = t * 12 / 1000;
		// bit 24 of the flags is gen7+'s way to say GGTT; bit 2 of the address was gen6's and i915 no longer uses it here
		bool global = f & PC_GGTT;
		if (a & 4) { global = true; a &= ~4ull; }
		if (a & 7) bad("qword write not qword aligned");
		if (f & PC_INDEX) {
			// GUESS: a client's indexed write is privileged
			if (user) { privileged++; return; }
			if (a >= 4096 - 4) { bad("status page index out of range"); return; }
			a += global ? reg[HWS_PGA] : cur.lrca; global = true;
		} else if (user && global) { privileged++; return; }
		store(a, global, (uint32_t)data); store(a + 4, global, (uint32_t)(data >> 32));
	}
	void one()
	{
		using namespace simreg;
		Src from = src;
		uint32_t head = reg[HEAD]; uint64_t bbWas = bb, indWas = indAt;
		uint32_t c = fetch();
		if (dead) return;
		reg[IPEHR] = c;
		reg[ACTHD] = from == RING ? head : from == INDIRECT ? (uint32_t)indWas : (uint32_t)bbWas;
		bool user = from == BATCH_PP;
		if (c >> 29 == 3) {
			if (c >> 16 == 0x7a00) { pipeControl(c); return; }
			nullPC = false;
			if (from == BATCH_GG) ggHas3d = true;
			if ((c >> 27 & 3) != 1) for (uint32_t n = (c & 0xff) + 1; n-- && !dead;) fetch();
			return;
		}
		if (c >> 29) { hang(c); return; }
		uint32_t op = c >> 23 & 0x3f, len = c & 0xff;
		bool global = c & 1 << 22;
		if (op) nullPC = false;
		switch (op) {
		case 0x00: break;
		case 0x02: irq(1); break;
		case 0x05:                                      // MI_ARB_CHECK. GUESS: preemption only here and in a ring's semaphore wait
			if (havePend && arbOn && from == RING) preempt();
			break;
		case 0x08: arbOn = c & 1; break;                // GUESS: not one of a client's privileged commands
		case 0x0a:
			if (from == RING || from == INDIRECT) { bad("MI_BATCH_BUFFER_END outside a batch"); break; }
			if (from == BATCH_GG && ggHas3d) { golden = true; goldenBatches++; ggHas3d = false; }
			src = RING;
			break;
		case 0x1c: {                                    // MI_SEMAPHORE_WAIT
			if (len != 2 || !(c & 1 << 15)) { hang(c); break; }
			uint32_t want = fetch(); uint64_t a = fetch64();
			if (user && global) { privileged++; break; }
			uint32_t *p = global ? gg(a) : pp(a, false), v = p ? *p : 0, f = c >> 12 & 7;
			bool ok = f == 0 ? v > want : f == 1 ? v >= want : f == 2 ? v < want : f == 3 ? v <= want : f == 4 ? v == want : v != want;
			if (!ok) {                                  // look again later
				reg[HEAD] = head; bb = bbWas; indAt = indWas;
				if (havePend && arbOn && from == RING) preempt();
			}
			break;
		}
		case 0x20: {                                    // MI_STORE_DWORD_IMM_GEN4
			if (len != 2) { hang(c); break; }
			uint64_t a = fetch64(); uint32_t v = fetch();
			if (user && global) privileged++; else store(a, global, v);
			break;
		}
		case 0x22:
			if (!(len & 1)) { hang(c); break; }
			for (uint32_t n = (len + 1) / 2; n-- && !dead;) {
				uint32_t r = fetch() & 0x7ffffc, v = fetch();
				if (user && !userReg(r)) privileged++; else set(r, v);
			}
			break;
		case 0x24: case 0x29: {                         // SRM, LRM
			if (len != 2) { hang(c); break; }
			uint32_t r = fetch() & 0x7ffffc; uint64_t a = fetch64();
			if (user && (global || (op == 0x29 && !userReg(r)))) { privileged++; break; }
			if (op == 0x24) store(a, global, reg[r]);
			else { uint32_t *p = global ? gg(a) : pp(a, false); if (p) set(r, *p); }
			break;
		}
		case 0x2a: {                                    // LRR
			if (len != 1) { hang(c); break; }
			uint32_t s = fetch() & 0x7ffffc, d = fetch() & 0x7ffffc;
			if (user && !userReg(d)) privileged++; else set(d, reg[s]);
			break;
		}
		case 0x31: {                                    // MI_BATCH_BUFFER_START_GEN8
			if (len != 1 || c & 1 << 22) { hang(c); break; }    // second level batches: not modelled
			uint64_t a = fetch64();
			bool toPp = c & 1 << 8;
			if (from == INDIRECT) { bad("batch start in the indirect context batch"); break; }
			if (user && !toPp) { privileged++; break; }
			if (a & 3) bad("batch address not aligned");
			if (toPp && !user) {
				userBatches++;
				if (!golden) coldBatches++;
				if (residueOwner && residueOwner != pml4) bad("a client's batch starts with another context's leftovers in L3/SLM");
				residueOwner = pml4;
				busyUntil = t + slowNs;
			}
			if (!toPp && from == RING) ggHas3d = false;
			bb = a; src = toPp ? BATCH_PP : BATCH_GG;
			break;
		}
		default: hang(c);
		}
	}
	void step()
	{
		using namespace simreg;
		if (rtcrAt && t >= rtcrAt) { rtcrAt = 0; reg[RTCR] = 0; tlb.clear(); }
		deliver();
		if (dead || !cur.valid || reg[MI_MODE] & STOP_RING || t < busyUntil) return;
		if (src == INDIRECT && indAt >= indEnd) src = RING;
		if (src == RING && reg[HEAD] == reg[TAIL]) { complete(); return; }
		one();
	}

	// ---- G9Ops ----
	static void log(void *c, const char *f, ...)
	{
		if (!((G9Sim *)c)->verbose) return;
		va_list a; va_start(a, f); printf("  g9: "); vprintf(f, a); puts(""); va_end(a);
	}
	G9Ops ops()
	{
		G9Ops o;
		o.ctx = this;
		o.rd = [](void *c, uint32_t r) { return ((G9Sim *)c)->rd(r); };
		o.wr = [](void *c, uint32_t r, uint32_t v) { ((G9Sim *)c)->wr(r, v); };
		o.rdPte = [](void *c, uint32_t e) -> uint64_t {
			G9Sim *s = (G9Sim *)c;
			if (e >= s->ggttEntries) { s->bad("GGTT entry out of range read"); return 0; }
			return s->gtt[e];
		};
		o.wrPte = [](void *c, uint32_t e, uint64_t v) {
			G9Sim *s = (G9Sim *)c;
			if (e >= s->ggttEntries) { s->bad("GGTT entry out of range written"); return; }
			if (e < s->border + G9_GUARD) { s->bad("wrote a GGTT entry of the display"); return; }
			if (v & 1 && v & ~(0x7ffffff000ull | 1)) s->bad("reserved bits in a GGTT entry");
			s->gtt[e] = v;
		};
		o.now = [](void *c) -> uint64_t { G9Sim *s = (G9Sim *)c; s->t += 200; for (int i = 0; i < 4; i++) s->step(); return s->t; };
		o.delay = [](void *c, uint32_t us) {
			G9Sim *s = (G9Sim *)c;
			uint64_t n = us < 64 ? (us ? us : 1) : 64;      // the time passes in slices, the engine working through it
			for (uint64_t i = 0; i < n; i++) { s->t += us * 1000ull / n; for (int j = 0; j < 16; j++) s->step(); }
		};
		o.alloc = [](void *c, uint32_t n, G9Mem *m) -> bool {
			G9Sim *s = (G9Sim *)c;
			if (!n) { s->bad("allocation of no pages"); return false; }
			m->cpu = aligned_alloc(4096, n * 4096ul); memset(m->cpu, 0, n * 4096ul);
			m->bus = new uint64_t[n]; m->pages = n; m->handle = m->cpu;
			for (uint32_t i = 0; i < n; i++) { s->mem[m->bus[i] = s->nextBus] = (uint8_t *)m->cpu + i * 4096ul; s->nextBus += 0x3000; }
			s->live[m->cpu] = *m; s->allocs++;
			return true;
		};
		o.free = [](void *c, G9Mem *m) {
			G9Sim *s = (G9Sim *)c;
			auto i = s->live.find(m->cpu);
			if (i == s->live.end()) { s->bad("freed DMA memory that isn't live"); return; }
			G9Mem k = i->second;
			for (uint32_t p = 0; p < k.pages; p++) s->mem.erase(k.bus[p]);
			s->live.erase(i); ::free(k.cpu); delete[] k.bus; s->allocs--;
		};
		o.heap = [](void *c, size_t n) -> void * { G9Sim *s = (G9Sim *)c; void *p = calloc(1, n ? n : 1); s->heap[p] = n; s->heaps++; return p; };
		o.unheap = [](void *c, void *p, size_t n) {
			G9Sim *s = (G9Sim *)c;
			auto i = s->heap.find(p);
			if (i == s->heap.end()) { s->bad("freed heap memory that isn't live"); return; }
			if (i->second != n) s->bad("heap memory freed with the wrong size");
			s->heap.erase(i); ::free(p); s->heaps--;
		};
		o.log = log;
		return o;
	}
};
