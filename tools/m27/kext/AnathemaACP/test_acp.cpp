// host test of acp.h against a model of the ACP: g++ -std=gnu++17 -fsanitize=address,undefined test_acp.cpp && ./a.out
#include "acp.h"
#include <assert.h>
#include <map>
#include <stdio.h>
#include <vector>
using namespace acp;

struct Model {
	std::map<uint32_t, uint32_t> r;
	std::vector<std::pair<uint32_t, uint32_t>> log;
	uint32_t pgfsm = 2;		// powered off
	bool dead = false, stuckPower = false, stuckReset = false, neverRuns = false;
	uint64_t count = 0;
	uint32_t us = 0;
	uint32_t rd(uint32_t o)
	{
		if (dead) return 0xffffffffu;
		switch (o) {
		case kPgfsmStatus: return pgfsm;
		case kSoftReset: return r[o];
		case kWovRxLinearHigh: return (uint32_t)(count >> 32);
		case kWovRxLinearLow: return (uint32_t)count;
		}
		return r[o];
	}
	void wr(uint32_t o, uint32_t v)
	{
		log.push_back({o, v});
		switch (o) {
		case kPgfsmControl: if (!stuckPower) pgfsm = 0; return;
		case kSoftReset: r[o] = v ? (stuckReset ? 0 : kSoftResetAudDone) : 0; return;
		case kWovPdmDmaEnable:
			if (v & 1) r[o] = neverRuns ? 1 : 3;
			else if (v & 2) r[o] = 0;
			return;
		}
		r[o] = v;
	}
	void delayUs(uint32_t n) { us += n; }
	size_t at(uint32_t o, uint32_t v) { for (size_t i = 0; i < log.size(); i++) if (log[i].first == o && log[i].second == v) return i; return (size_t)-1; }
};

int main()
{
	// not there, or a revision we do not know
	{ Model m; m.dead = true; Acp<Model> a(m, kRev70); assert(a.init() == Step::NotThere); assert(!a.probe().alive); }
	{ Model m; Acp<Model> a(m, 0x60); assert(a.init() == Step::Unsupported); assert(m.log.empty()); }

	// the pin configuration says whether PDM microphones are wired
	assert(pinsHavePdm(4) && pinsHavePdm(20) && pinsHavePdm(6) && !pinsHavePdm(2) && !pinsHavePdm(0) && !pinsHavePdm(16));
	assert(pinsHaveSoundWire(2) && pinsHaveSoundWire(6) && !pinsHaveSoundWire(4));

	// ACP 7.0: power on writes 0x1f, then control, reset (1, wait for done, 0, wait for 0), zsc, pme; and the interrupts stay off
	{
		Model m; m.r[kPinConfig] = 5;
		Acp<Model> a(m, kRev70);
		Info i = a.probe();
		assert(i.alive && i.pdmPins && !i.sdwPins && i.pgfsm == 2 && m.log.empty());	// reading changes nothing
		assert(a.init() == Step::Ok);
		assert(m.at(kPgfsmControl, 0x1f) != (size_t)-1);
		size_t pw = m.at(kPgfsmControl, 0x1f), ct = m.at(kControl, 1), r1 = m.at(kSoftReset, 1), r0 = m.at(kSoftReset, 0);
		assert(pw < ct && ct < r1 && r1 < r0);
		assert(m.at(kZscDspCtrl, 0) != (size_t)-1 && m.at(kPmeEn, 1) != (size_t)-1);
		assert(m.at(kExtIntrEnb, 1) == (size_t)-1 && m.at(kExtIntrCntl, 0x20000000) == (size_t)-1);
	}
	// 6.3: power on writes 1 and no PME
	{ Model m; Acp<Model> a(m, kRev63); assert(a.init() == Step::Ok); assert(m.at(kPgfsmControl, 1) != (size_t)-1); assert(m.at(kPmeEn, 1) == (size_t)-1); }
	// already on: no power write
	{ Model m; m.pgfsm = 0; Acp<Model> a(m, kRev70); assert(a.init() == Step::Ok); assert(m.at(kPgfsmControl, 0x1f) == (size_t)-1); }
	// failures end the step they belong to
	{ Model m; m.stuckPower = true; Acp<Model> a(m, kRev70); assert(a.init() == Step::PowerOn); assert(m.us >= 2000); }
	{ Model m; m.stuckReset = true; Acp<Model> a(m, kRev70); assert(a.init() == Step::Reset); }

	// ring: four pages, each a 64-bit entry in SRAM with bit 31 of the high word set
	{
		Model m; m.pgfsm = 0;
		Acp<Model> a(m, kRev70);
		assert(a.init() == Step::Ok);
		uint64_t pg[4] = {0x10000000, 0x10001000, 0x12345000, 0x1'0000'7000ull};
		a.setRing(pg, 4, 16384, 4096);
		assert(m.r[kAtuBaseAddrGrp1] == (kSramPte | 0x80000000u) && m.r[kAtuPageSizeGrp1] == 2 && m.r[kAtuCtrl] == 1);
		assert(m.r[kScratch0] == 0x10000000 && m.r[kScratch0 + 4] == 0x80000000u);
		assert(m.r[kScratch0 + 16] == 0x12345000 && m.r[kScratch0 + 24] == 0x7000 && m.r[kScratch0 + 28] == 0x80000001u);
		assert(m.r[kWovRxRingBufAddr] == kPdmWindow && m.r[kWovRxRingBufSize] == 16384 && m.r[kWovRxWatermark] == 4096);

		// start: two channels, decimation, clock, gain 3 in the misc register's bits 4:3 and nothing else of it, enable, DMA
		m.r[kWovMiscCtrl] = 0x61;
		m.count = 1000;
		assert(a.start(3) == Step::Ok && a.running());
		assert(m.r[kWovPdmChannels] == 0 && m.r[kWovPdmDecimation] == 2 && m.r[kWovClkCtrl] == 7);
		assert(m.r[kWovMiscCtrl] == (0x61 | 0x18) && m.r[kWovPdmEnable] == 1);
		assert(a.base == 1000 && a.position() == 0);
		m.count = 1000 + 16384 + 300;			// one turn of the ring and a little more
		assert(a.position() == 300);
		m.count = 0x1'0000'0000ull + 1000 + 8;		// the high word counts too
		assert(a.position() == (uint32_t)((0x1'0000'0000ull + 8) % 16384));
		assert(a.start(0) == Step::Ok);			// already running: nothing is touched again
		size_t n = m.log.size();
		assert(a.start(1) == Step::Ok && m.log.size() == n + 2);	// only the two registers that start() always sets
		// stop: DMA off first, then the PDM block, then the FIFO flush
		assert(a.stop() == Step::Ok && !a.running());
		size_t d = m.at(kWovPdmDmaEnable, 2), e = m.at(kWovPdmEnable, 0), f = m.at(kWovPdmFifoFlush, 1);
		assert(d < e && e < f);
		assert(a.stop() == Step::Ok);			// stopping a stopped one is fine
		// gain is clamped to the two bits
		m.neverRuns = false; assert(a.start(9) == Step::Ok); assert((m.r[kWovMiscCtrl] & 0x18) == 0x18);
	}
	{ Model m; m.pgfsm = 0; m.neverRuns = true; Acp<Model> a(m, kRev70); assert(a.start(3) == Step::PdmStart); }
	puts("acp: all passed");
	return 0;
}
