// AMD Audio CoProcessor (ACP, PCI 1022:15e2) PDM microphone path: register-level logic, no IOKit, so that a host test can run it.
//
// The sequences are what Linux does for the same hardware (sound/soc/amd/ps/: ps-common.c power on, reset, interrupts;
// ps-pdm-dma.c ring buffer, clock, start and stop; the register map is include/sound/acp63_chip_offset_byte.h), for the ACP 6.3
// (PCI revision 0x63) and ACP 7.x (0x70, 0x71, 0x72: Strix Point is 7.0) parts. Linux is GPL-2.0; what is here is the register
// order and the values, written again.
//
// Bus: u32 rd(u32 byteOffset), void wr(u32 byteOffset, u32 value), void delayUs(u32).
#pragma once
#include <stdint.h>

namespace acp {

enum : uint32_t {
	// ACP AXI-to-AXI address translation: PDM's ring sits at kPdmWindow in the ACP's own address space and reaches host memory
	// through 4 KiB pages whose addresses are written (as 64-bit entries) into the ACP's SRAM at kSramPte
	kAtuPageSizeGrp1 = 0x0000C00, kAtuBaseAddrGrp1 = 0x0000C04, kAtuCtrl = 0x0000C40,
	kSoftReset = 0x0001000, kControl = 0x0001004, kStatus = 0x0001008, kZscDspCtrl = 0x0001014, kZscSts = 0x0001018,
	kPgfsmControl = 0x0001024, kPgfsmStatus = 0x0001028,
	kPmeEn = 0x0001400, kPinConfig = 0x0001440, kExtIntrEnb = 0x0001A00, kExtIntrCntl = 0x0001A04, kExtIntrStat = 0x0001A0C,
	kWovPdmEnable = 0x0002C04, kWovPdmDmaEnable = 0x0002C08, kWovRxRingBufAddr = 0x0002C0C, kWovRxRingBufSize = 0x0002C10,
	kWovRxLinearHigh = 0x0002C18, kWovRxLinearLow = 0x0002C1C, kWovRxWatermark = 0x0002C20, kWovPdmFifoFlush = 0x0002C24,
	kWovPdmChannels = 0x0002C28, kWovPdmDecimation = 0x0002C2C, kWovMiscCtrl = 0x0002C5C, kWovClkCtrl = 0x0002C60,
	kScratch0 = 0x0010000,

	kSramPte = 0x03800000, kPdmWindow = 0x4000000, kPageSize4k = 2,
	kSoftResetAudDone = 0x00010001, kPdmClkMask = 7, kGainMask = 0x18, kGainShift = 3, kDecimation = 2,
	kPdmDmaRunning = 2, kPageBytes = 4096,
	kTimeoutUs = 20000 * 5,		// Linux: 20000 tries, 5 us apart
};

enum : uint8_t { kRev63 = 0x63, kRev70 = 0x70, kRev71 = 0x71, kRev72 = 0x72 };

inline bool revSupported(uint8_t r) { return r == kRev63 || r == kRev70 || r == kRev71 || r == kRev72; }

// ACP_PIN_CONFIG, which the BIOS has set: the pins that are PDM microphone (is_pdm_config) and the pins that are SoundWire
inline bool pinsHavePdm(uint32_t c)
{
	switch (c) {
	case 4: case 5: case 10: case 11: case 20:
	case 6: case 7: case 12: case 8: case 13: case 14: case 17: case 18: case 19:
		return true;
	}
	return false;
}
inline bool pinsHaveSoundWire(uint32_t c)
{
	switch (c) {
	case 2: case 3: case 16:
	case 6: case 7: case 12: case 8: case 13: case 14: case 17: case 18: case 19:
		return true;
	}
	return false;
}

enum class Step { Ok, NotThere, Unsupported, PowerOn, Reset, PdmStart, PdmStop };

inline const char *name(Step s)
{
	switch (s) {
	case Step::Ok: return "ok";
	case Step::NotThere: return "registers read back all ones (not powered, or no device)";
	case Step::Unsupported: return "PCI revision not one of 0x63, 0x70, 0x71, 0x72";
	case Step::PowerOn: return "power on did not finish";
	case Step::Reset: return "soft reset did not finish";
	case Step::PdmStart: return "PDM DMA did not start";
	case Step::PdmStop: return "PDM DMA did not stop";
	}
	return "?";
}

// what is there before anything is changed: reads only
struct Info {
	uint32_t pgfsm = 0, control = 0, status = 0, softReset = 0, zscSts = 0, pinConfig = 0, pme = 0, intrEnb = 0, intrCntl = 0, intrStat = 0;
	uint32_t pdmEnable = 0, pdmDma = 0, clk = 0, misc = 0, ringAddr = 0, ringSize = 0, linear = 0;
	bool alive = false, pdmPins = false, sdwPins = false;
};

template <class Bus>
struct Acp {
	Bus *bus = nullptr;
	uint8_t rev = 0;
	uint64_t base = 0;	// the byte count when this capture began
	uint32_t ringBytes = 0;
	Acp() = default;
	Acp(Bus &b, uint8_t revision) : bus(&b), rev(revision) {}

	template <class Pred>
	bool poll(uint32_t reg, Pred ok, uint32_t timeoutUs, uint32_t stepUs = 5)
	{
		for (uint32_t t = 0;; t += stepUs) {
			if (ok(bus->rd(reg)))
				return true;
			if (t >= timeoutUs)
				return false;
			bus->delayUs(stepUs);
		}
	}

	Info probe()
	{
		Info i;
		i.pgfsm = bus->rd(kPgfsmStatus); i.control = bus->rd(kControl); i.status = bus->rd(kStatus);
		i.softReset = bus->rd(kSoftReset); i.zscSts = bus->rd(kZscSts); i.pinConfig = bus->rd(kPinConfig); i.pme = bus->rd(kPmeEn);
		i.intrEnb = bus->rd(kExtIntrEnb); i.intrCntl = bus->rd(kExtIntrCntl); i.intrStat = bus->rd(kExtIntrStat);
		i.pdmEnable = bus->rd(kWovPdmEnable); i.pdmDma = bus->rd(kWovPdmDmaEnable); i.clk = bus->rd(kWovClkCtrl);
		i.misc = bus->rd(kWovMiscCtrl); i.ringAddr = bus->rd(kWovRxRingBufAddr); i.ringSize = bus->rd(kWovRxRingBufSize);
		i.linear = bus->rd(kWovRxLinearLow);
		i.alive = !(i.pgfsm == 0xffffffffu && i.control == 0xffffffffu && i.status == 0xffffffffu);
		i.pdmPins = pinsHavePdm(i.pinConfig);
		i.sdwPins = pinsHaveSoundWire(i.pinConfig);
		return i;
	}

	// power on, soft reset, no interrupts (the ring is polled), as ps-common.c's acp63_init / acp70_init without the interrupt enable
	Step init()
	{
		if (!revSupported(rev))
			return Step::Unsupported;
		uint32_t v = bus->rd(kPgfsmStatus);
		if (v == 0xffffffffu && bus->rd(kControl) == 0xffffffffu)
			return Step::NotThere;
		if (v) {	// not on yet
			if (rev == kRev63) {
				if ((v & 3) != 1)	// 1: power on in progress
					bus->wr(kPgfsmControl, 1);
			} else if (v & 0xff) {
				bus->wr(kPgfsmControl, 0x1f);
			}
			if (!poll(kPgfsmStatus, [](uint32_t x) { return x == 0; }, rev == kRev63 ? 500 * 5 : 2000))
				return Step::PowerOn;
		}
		bus->wr(kControl, 1);
		bus->wr(kSoftReset, 1);
		if (!poll(kSoftReset, [](uint32_t x) { return (x & kSoftResetAudDone) != 0; }, rev == kRev63 ? 500 * 5 : 2000))
			return Step::Reset;
		bus->wr(kSoftReset, 0);
		if (!poll(kSoftReset, [](uint32_t x) { return x == 0; }, rev == kRev63 ? 500 * 5 : 2000))
			return Step::Reset;
		bus->wr(kZscDspCtrl, 0);
		if (rev != kRev63)
			bus->wr(kPmeEn, 1);
		return Step::Ok;
	}

	// the ring: pages (4 KiB each, as host physical addresses), then its place in the ACP's address space and its size
	void setRing(const uint64_t *pages, uint32_t n, uint32_t bytes, uint32_t period)
	{
		bus->wr(kAtuBaseAddrGrp1, kSramPte | 0x80000000u);
		bus->wr(kAtuPageSizeGrp1, kPageSize4k);
		uint32_t at = 0;
		for (uint32_t p = 0; p < n; p++, at += 8) {
			bus->wr(kScratch0 + at, (uint32_t)pages[p]);
			bus->wr(kScratch0 + at + 4, (uint32_t)(pages[p] >> 32) | 0x80000000u);
		}
		bus->wr(kWovRxRingBufAddr, kPdmWindow);
		bus->wr(kWovRxRingBufSize, bytes);
		bus->wr(kWovRxWatermark, period);
		bus->wr(kAtuCtrl, 1);
		ringBytes = bytes;
	}

	uint64_t counter()
	{
		uint64_t hi = bus->rd(kWovRxLinearHigh);
		return hi << 32 | bus->rd(kWovRxLinearLow);
	}

	bool running()
	{
		return (bus->rd(kWovPdmEnable) & 1) && (bus->rd(kWovPdmDmaEnable) & kPdmDmaRunning);
	}

	// gain: 0..3, the two bits Linux sets from its pdm_gain parameter (default 3)
	Step start(uint32_t gain)
	{
		bus->wr(kWovPdmChannels, 0);	// two channels
		bus->wr(kWovPdmDecimation, kDecimation);
		base = counter();
		if (running())
			return Step::Ok;
		bus->wr(kWovClkCtrl, kPdmClkMask);
		uint32_t m = bus->rd(kWovMiscCtrl);
		m = (m & ~(uint32_t)kGainMask) | ((gain > 3 ? 3 : gain) << kGainShift);
		bus->wr(kWovMiscCtrl, m);
		bus->wr(kWovPdmEnable, 1);
		bus->wr(kWovPdmDmaEnable, 1);
		return poll(kWovPdmDmaEnable, [](uint32_t x) { return (x & kPdmDmaRunning) == kPdmDmaRunning; }, kTimeoutUs) ? Step::Ok : Step::PdmStart;
	}

	Step stop()
	{
		if (!running())
			return Step::Ok;
		uint32_t enable = bus->rd(kWovPdmEnable);
		if (bus->rd(kWovPdmDmaEnable) & 1) {
			bus->wr(kWovPdmDmaEnable, 2);
			if (!poll(kWovPdmDmaEnable, [](uint32_t x) { return (x & kPdmDmaRunning) == 0; }, kTimeoutUs))
				return Step::PdmStop;
		}
		if (enable == 1)
			bus->wr(kWovPdmEnable, 0);
		bus->wr(kWovPdmFifoFlush, 1);
		return Step::Ok;
	}

	// bytes into the ring since the capture began
	uint32_t position()
	{
		if (!ringBytes)
			return 0;
		return (uint32_t)((counter() - base) % ringBytes);
	}
};

} // namespace acp
