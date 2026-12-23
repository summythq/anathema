#pragma once
// Cirrus CS35L56 speaker amplifier tuning files (Cirrus "WMDR" coefficient .bin), host-testable.
// The Zenbook S16 UM5606WA has four CS35L56 on I2C bus I2CB (ACPI _HID CSC3556, addresses 0x30-0x33,
// shared reset GPIO 9, interrupt GPIO 11). linux-firmware carries one tuning file per amp,
// cirrus/cs35l56-b0-dsp1-misc-10431df3-ampN.bin, and no .wmfw: the tuning goes onto the amp's ROM firmware.
// Without it the amps give no sound in HDA bridge mode (Linux cs35l56 documentation).
//
// File layout as the files show it (and as Linux cs_dsp_load_coeff reads it): "WMDR", le32 header length,
// le32 version, le32 core id; then blocks of le16 offset, le16 type, le32 algorithm id, le32 algorithm version,
// le32 sample rate, le32 length, data padded to 4 bytes. Informational types are 0xfe00 (name), 0xff00 (info),
// 0xfc00 (metadata). 0xf000 is an absolute register address. Other types are a DSP memory region relative to an
// algorithm's base in that region, which the ROM firmware's algorithm list gives (read from the chip).
#include <stdint.h>
#include <stddef.h>

namespace cs35l56 {

enum : uint16_t { kAbsolute = 0xf000, kMetadata = 0xfc00, kName = 0xfe00, kInfo = 0xff00 };
// wmfw region types used in coefficient blocks
enum : uint16_t { kAdsp2Xm = 0x05, kAdsp2Ym = 0x06, kHaloPmPacked = 0x10, kHaloXmPacked = 0x11, kHaloYmPacked = 0x12 };

// DSP1 memory windows of the CS35L56 (Linux include/sound/cs35l56.h). Verify against the chip's first readback.
constexpr uint32_t kXmPacked = 0x2000000, kXmUnpacked24 = 0x2800000, kYmPacked = 0x2C00000,
                   kYmUnpacked24 = 0x3400000, kPm = 0x3800000;

inline uint32_t rd32(const uint8_t *p) { return p[0] | (p[1] << 8) | (p[2] << 16) | (uint32_t(p[3]) << 24); }
inline uint16_t rd16(const uint8_t *p) { return uint16_t(p[0] | (p[1] << 8)); }

struct Block {
    uint16_t offset, type;
    uint32_t alg, algVer, rate, len;
    const uint8_t *data;
};

// Walks the file. Every length is checked against the file before use; the walk must end exactly at the end.
template <class Fn>
bool forEachBlock(const uint8_t *b, size_t n, Fn fn) {
    if (!b || n < 16 || b[0] != 'W' || b[1] != 'M' || b[2] != 'D' || b[3] != 'R') return false;
    uint32_t hl = rd32(b + 4);
    if (hl < 16 || hl > n) return false;
    size_t p = hl;
    while (p < n) {
        if (n - p < 20) return false;
        Block k{rd16(b + p), rd16(b + p + 2), rd32(b + p + 4), rd32(b + p + 8), rd32(b + p + 12), rd32(b + p + 16), nullptr};
        size_t padded = (size_t(k.len) + 3) & ~size_t(3);
        if (k.len > n || padded > n - p - 20) return false;
        k.data = b + p + 20;
        if (!fn(k)) return false;
        p += 20 + padded;
    }
    return p == n;
}

// One algorithm in the ROM firmware's list: its id and its base (in DSP words) in XM and YM.
struct Alg { uint32_t id, xmBase, ymBase; };

// Register address for an algorithm-relative block (Linux halo region_to_reg, then + byte offset).
inline bool regionAddress(uint16_t type, const Alg &a, uint16_t offset, uint32_t &reg) {
    switch (type) {
    case kHaloXmPacked: reg = ((kXmPacked + a.xmBase * 3) & ~3u) + offset; return true;
    case kHaloYmPacked: reg = ((kYmPacked + a.ymBase * 3) & ~3u) + offset; return true;
    case kAdsp2Xm: reg = kXmUnpacked24 + a.xmBase * 4 + offset; return true;
    case kAdsp2Ym: reg = kYmUnpacked24 + a.ymBase * 4 + offset; return true;
    }
    return false;
}

inline bool dspMemory(uint32_t reg, uint32_t len);
struct Write { uint32_t reg; const uint8_t *data; uint32_t len; };
struct Summary {
    unsigned blocks = 0, writes = 0, bytes = 0;
    const uint8_t *name = nullptr; uint32_t nameLen = 0;
    bool requiresReinit = false;
    unsigned skipped = 0;                 // blocks of algorithms the chip's ROM does not list (skipUnknown only)
    uint32_t skippedAlg[4] = {0, 0, 0, 0};  // the first few of those algorithm ids, for the log
};
enum class Plan { Ok, BadFile, UnknownType, UnknownAlg, BadLength, AbsoluteRefused, OutOfRange };

// skipUnknown: a block whose algorithm is not in `algs` is skipped and counted instead of failing the plan.
// Turns the file into register writes (whole 32-bit registers). sink(Write) gets each write in file order and may refuse (false).
template <class Algs, class Sink>
Plan plan(const uint8_t *b, size_t n, const Algs &algs, Sink sink, Summary &sum, uint32_t *badAlg = nullptr, bool skipUnknown = false) {
    sum = Summary{};
    Plan res = Plan::Ok;
    bool ok = forEachBlock(b, n, [&](const Block &k) {
        ++sum.blocks;
        if (k.type == kName) { sum.name = k.data; sum.nameLen = k.len; return true; }
        if (k.type == kInfo) {
            static const char want[] = "requires_reinit=true";
            sum.requiresReinit = k.len >= sizeof want - 1;
            for (unsigned i = 0; sum.requiresReinit && i < sizeof want - 1; ++i) sum.requiresReinit = k.data[i] == want[i];
            return true;
        }
        if (k.type == kMetadata) return true;
        uint32_t reg;
        if (k.type == kAbsolute) { res = Plan::AbsoluteRefused; return false; }
        else {
            const Alg *a = algs(k.alg);
            // Linux cs_dsp skips (warns about) blocks of an algorithm the running firmware does not have; skipUnknown does the same.
            if (!a && skipUnknown) {
                if (sum.skipped < 4) sum.skippedAlg[sum.skipped] = k.alg;
                ++sum.skipped; return true;
            }
            if (!a) { res = Plan::UnknownAlg; if (badAlg) *badAlg = k.alg; return false; }
            if (!regionAddress(k.type, *a, k.offset, reg)) { res = Plan::UnknownType; return false; }
            // cs_dsp writes the block as raw bytes; it must be whole 32-bit registers.
            if (!k.len || k.len % 4) { res = Plan::BadLength; return false; }
        }
        if (!dspMemory(reg, k.len)) { res = Plan::OutOfRange; return false; }
        ++sum.writes; sum.bytes += k.len;
        if (!sink(Write{reg, k.data, k.len})) { res = Plan::BadLength; return false; }
        return true;
    });
    if (!ok && res == Plan::Ok) res = Plan::BadFile;
    return res;
}

// I2C framing: 32-bit register address and 32-bit values, both big-endian (regmap reg_bits=32, val_bits=32).
// Tuning data in the file is already in the chip's byte order and goes out unchanged after the address.
inline unsigned frameWrite(uint8_t *out, size_t cap, uint32_t reg, const uint8_t *data, uint32_t len) {
    if (cap < 4u + len) return 0;
    out[0] = uint8_t(reg >> 24); out[1] = uint8_t(reg >> 16); out[2] = uint8_t(reg >> 8); out[3] = uint8_t(reg);
    for (uint32_t i = 0; i < len; ++i) out[4 + i] = data[i];
    return 4 + len;
}


// ---- the ROM firmware's algorithm list --------------------------------------------------------------------
// Linux cs_dsp_halo_setup_algs: at the start of XM (unpacked 24-bit window, 0x2800000) sit big-endian 32-bit words:
//   wmfw_v3_id_hdr  core_id, block_rev, vendor_id, id, ver            (5 words)
//   xm_base, xm_size, ym_base, ym_size, n_algs                          (5 words)
//   n_algs x { id, ver, xm_base, xm_size, ym_base, ym_size }            (6 words each)
//   terminator 0xbedead
// n_algs must be 1..1024. The bases are in DSP words (see regionAddress). Reads go through a block reader.
constexpr unsigned kHaloIdWords = 10, kHaloAlgWords = 6, kMaxAlgs = 1024;
constexpr uint32_t kAlgListEnd = 0xbedead;
inline uint32_t be32(const uint8_t *p) { return (uint32_t(p[0]) << 24) | (p[1] << 16) | (p[2] << 8) | p[3]; }

struct AlgList {
    static constexpr unsigned kCap = 64;      // the ROM firmware lists far fewer than this; more is refused
    uint32_t coreId = 0, fwId = 0, fwVer = 0, n = 0;
    Alg alg[kCap];
    const Alg *find(uint32_t id) const { for (unsigned i = 0; i < n; ++i) if (alg[i].id == id) return &alg[i]; return nullptr; }
};
enum class ListResult { Ok, ReadFailed, BadCount, BadEnd, TooMany };
// read(reg, buf, len): block read. Reads the 10-word header first, then the list and the terminator word.
template <class Read>
ListResult readAlgList(Read read, AlgList &out) {
    out = AlgList{};
    uint8_t h[kHaloIdWords * 4];
    if (!read(kXmUnpacked24, h, sizeof h)) return ListResult::ReadFailed;
    uint32_t n = be32(h + 36);
    if (n == 0 || n > kMaxAlgs) return ListResult::BadCount;
    if (n > AlgList::kCap) return ListResult::TooMany;
    uint8_t body[AlgList::kCap * kHaloAlgWords * 4 + 4];
    unsigned len = n * kHaloAlgWords * 4 + 4;
    if (!read(kXmUnpacked24 + kHaloIdWords * 4, body, len)) return ListResult::ReadFailed;
    if ((be32(body + n * kHaloAlgWords * 4) & 0xffffff) != kAlgListEnd) return ListResult::BadEnd;
    out.coreId = be32(h); out.fwId = be32(h + 12); out.fwVer = be32(h + 16); out.n = n;
    for (unsigned i = 0; i < n; ++i) {
        const uint8_t *a = body + i * kHaloAlgWords * 4;
        out.alg[i] = {be32(a), be32(a + 8), be32(a + 16)};
    }
    return ListResult::Ok;
}

// ---- what a tuning file may write -----------------------------------------------------------------------------
// The files from linux-firmware only ever write algorithm data in DSP memory. Anything else (an absolute register,
// which could reach the boost, the clocks or the power stage) is refused, as is any write outside the DSP memory windows
// or past a window's end. Windows: XM/YM/PM packed and unpacked, 0x2000000 to 0x3FFFFFF, each at most 0x400000 apart.
inline bool dspMemory(uint32_t reg, uint32_t len) {
    if (!len || reg < kXmPacked || reg >= 0x4000000 || len > 0x100000) return false;
    return reg + len <= 0x4000000;
}

// Amp N (1-based, as the file names count) is the N-th address in the ACPI "cirrus,dev-index" list.
inline int ampAddress(unsigned amp) {
    static const uint8_t idx[4] = {0x30, 0x31, 0x32, 0x33};
    return amp >= 1 && amp <= 4 ? idx[amp - 1] : -1;
}
} // namespace cs35l56
