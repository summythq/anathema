#pragma once
// Cirrus CS35L56 firmware patch (.wmfw) for the Zenbook S16 amps, host-testable.
// The amps come up on the bare ROM (PROTECTION_STATUS bit 0, FIRMWARE_MISSING): the BIOS does not patch them. Linux then needs
// the generic patch cirrus/cs35l56/CS35L56_Rev3.11.16.wmfw (linux-firmware links it as cs35l56-b0-dsp1-misc-10431df3.wmfw) as well
// as the per-amp tuning, shuts the firmware down, writes both into DSP memory, resets the chip and waits for it to boot.
// This file only turns the .wmfw into register writes, the way Linux cs_dsp_load() does for a HALO core, and refuses anything else.
//
// File layout: "WMFW", le32 header length (0x28), le16 rev, u8 core (4 = HALO), u8 version (3); four le32 memory sizes;
// 12 byte footer; then regions of { le32 word (low 24 bits offset in DSP words, top byte type), le32 length, data }.
#include "cs35l56_tuning.h"

namespace cs35l56 {

enum : uint8_t { kWmfwAbsolute = 0xf0, kWmfwAlgData = 0xf2, kWmfwMetadata = 0xfc, kWmfwName = 0xfe, kWmfwInfo = 0xff };
constexpr uint32_t kWmfwHeaderLen = 0x28;

enum class PatchPlan { Ok, BadFile, WrongCore, BadVersion, AbsoluteRefused, UnknownType, BadLength, OutOfRange, SinkRefused };
struct PatchSummary { unsigned regions = 0, writes = 0; uint32_t bytes = 0; uint16_t rev = 0; uint32_t sizes[4] = {0, 0, 0, 0}; };

// Linux cs_dsp_halo_region_to_reg(): offsets are in DSP words.
inline bool wmfwAddress(uint8_t type, uint32_t off, uint32_t &reg) {
    switch (type) {
    case kAdsp2Xm: reg = kXmUnpacked24 + off * 4; return true;
    case kAdsp2Ym: reg = kYmUnpacked24 + off * 4; return true;
    case kHaloXmPacked: reg = (kXmPacked + off * 3) & ~3u; return true;
    case kHaloYmPacked: reg = (kYmPacked + off * 3) & ~3u; return true;
    case kHaloPmPacked: reg = kPm + off * 5; return true;
    }
    return false;
}

// sink(Write) gets each memory write in file order and may refuse (false).
template <class Sink>
PatchPlan planPatch(const uint8_t *b, size_t n, Sink sink, PatchSummary &sum) {
    sum = PatchSummary{};
    if (!b || n <= kWmfwHeaderLen || b[0] != 'W' || b[1] != 'M' || b[2] != 'F' || b[3] != 'W') return PatchPlan::BadFile;
    if (rd32(b + 4) != kWmfwHeaderLen) return PatchPlan::BadFile;     // 12 header + 16 sizes + 12 footer
    sum.rev = rd16(b + 8);
    if (b[10] != 4) return PatchPlan::WrongCore;                      // WMFW_HALO
    if (b[11] != 3) return PatchPlan::BadVersion;
    for (int i = 0; i < 4; ++i) sum.sizes[i] = rd32(b + 12 + 4 * i);
    size_t pos = kWmfwHeaderLen;
    while (pos < n) {
        if (n - pos < 8) return PatchPlan::BadFile;
        uint32_t word = rd32(b + pos), len = rd32(b + pos + 4);
        if (len > n - pos - 8) return PatchPlan::BadFile;
        const uint8_t type = uint8_t(word >> 24);
        const uint32_t off = word & 0xffffff;
        const uint8_t *data = b + pos + 8;
        ++sum.regions;
        if (type == kWmfwAbsolute) return PatchPlan::AbsoluteRefused;
        if (type == kWmfwAlgData || type == kWmfwMetadata || type == kWmfwName || type == kWmfwInfo) {
            // text and control descriptions: nothing goes to the chip
        } else {
            uint32_t reg;
            if (!wmfwAddress(type, off, reg)) return PatchPlan::UnknownType;
            if (!len || len % 4) return PatchPlan::BadLength;
            if (!dspMemory(reg, len)) return PatchPlan::OutOfRange;
            ++sum.writes; sum.bytes += len;
            if (!sink(Write{reg, data, len})) return PatchPlan::SinkRefused;
        }
        pos += 8 + len;
    }
    return sum.writes ? PatchPlan::Ok : PatchPlan::BadFile;
}

} // namespace cs35l56
