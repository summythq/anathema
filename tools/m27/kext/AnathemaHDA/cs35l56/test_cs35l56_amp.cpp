// g++ -std=gnu++17 -fsanitize=address,undefined test_cs35l56_amp.cpp -o /tmp/t && /tmp/t [amp1.bin]
#include "cs35l56_amp.h"
#include <algorithm>
#include <cassert>
#include <cstdio>
#include <cstring>
#include <map>
#include <vector>
using namespace cs35l56;

struct Chip {
    std::map<uint32_t, uint32_t> r;
    bool inReset = false, ready = false, mboxStuck = false, nack = false;
    unsigned resets = 0, blocks = 0, blockBytes = 0;
    std::vector<uint32_t> mboxLog;
    unsigned haloAfter = 3, haloReads = 0;
    std::vector<uint32_t> order;       // mailbox commands in order of arrival, interleaved with block writes (0xffffffff)
    Chip() { r[kDevId] = 0x35A56; r[kRevId] = 0xB2; r[kRestrictSts1] = 0; r[kProtectionStatus] = 0; r[kFwVer] = 0x30010; }
    void resetPin(bool a) { if (a) { inReset = true; ready = false; ++resets; haloReads = 0; } else inReset = false; }
    void sleepUs(unsigned) { if (!inReset) ready = true; }
    bool read(uint32_t reg, uint32_t &v) {
        if (nack || !ready) return false;
        if (reg == kHaloState) { v = ++haloReads > haloAfter ? kHaloBootDone : kHaloShutdown; return true; }
        v = r[reg]; return true;
    }
    bool write(uint32_t reg, uint32_t v) {
        if (nack || !ready) return false;
        if (reg == kVirtualMbox1) { mboxLog.push_back(v); order.push_back(v); r[reg] = mboxStuck ? v : 0; return true; }
        r[reg] = v; return true;
    }
    bool writeBlock(uint32_t, const uint8_t *, uint32_t n) { if (!ready) return false; ++blocks; blockBytes += n; order.push_back(0xffffffff); return true; }
};

static void put16(std::vector<uint8_t> &v, uint16_t x) { v.push_back(uint8_t(x)); v.push_back(uint8_t(x >> 8)); }
static void put32(std::vector<uint8_t> &v, uint32_t x) { for (int i = 0; i < 4; ++i) v.push_back(uint8_t(x >> (8 * i))); }
static std::vector<uint8_t> tiny(bool reinit) {
    std::vector<uint8_t> v = {'W', 'M', 'D', 'R'}; put32(v, 16); put32(v, 0); put32(v, 0);
    put16(v, 0x10); put16(v, kHaloXmPacked); put32(v, 0x9f206); put32(v, 0); put32(v, 0); put32(v, 12);
    for (int i = 0; i < 12; ++i) v.push_back(uint8_t(i));
    if (reinit) {
        const char *s = "requires_reinit=true";
        put16(v, 0); put16(v, kInfo); put32(v, 0); put32(v, 0); put32(v, 0); put32(v, 20);
        for (int i = 0; i < 20; ++i) v.push_back(s[i]);
    }
    return v;
}
static const Alg *algs(uint32_t id) { static Alg a{0x9f206, 0x100, 0x100}; return id == 0x9f206 ? &a : nullptr; }

int main(int argc, char **argv) {
    auto t = tiny(false);
    { Chip c; Amp<Chip> a(c);
      assert(a.bringUp(t.data(), t.size(), algs) == Step::Ok && c.resets == 1 && c.blocks == 1 && c.blockBytes == 12);
      assert(a.info.devId == 0x35A56 && a.info.fwVer == 0x30010 && !a.info.firmwareMissing && a.info.tuningWrites == 1);
      // order: prevent hibernate, tuning block, play
      assert(c.order.size() == 3 && c.order[0] == MboxPreventHibernate && c.order[1] == 0xffffffff && c.order[2] == MboxAudioPlay);
      assert(a.shutdown() && c.mboxLog.back() == MboxAllowHibernate); }
    { auto r = tiny(true); Chip c; Amp<Chip> a(c);
      assert(a.bringUp(r.data(), r.size(), algs) == Step::Ok && c.order[c.order.size() - 2] == MboxAudioReinit && c.order.back() == MboxAudioPlay); }
    { Chip c; c.r[kDevId] = 0x35A63; Amp<Chip> a(c); assert(a.bringUp(t.data(), t.size(), algs) == Step::WrongDevice && c.blocks == 0); }
    { Chip c; c.r[kRevId] = 0xA0; Amp<Chip> a(c); assert(a.bringUp(t.data(), t.size(), algs) == Step::WrongRevision && c.blocks == 0); }
    { Chip c; c.r[kRestrictSts1] = 2; Amp<Chip> a(c); assert(a.bringUp(t.data(), t.size(), algs) == Step::Restricted); }
    { Chip c; c.haloAfter = 1000000; Amp<Chip> a(c); assert(a.bringUp(t.data(), t.size(), algs) == Step::NotBooted && c.blocks == 0); }
    { Chip c; c.nack = true; Amp<Chip> a(c); assert(a.bringUp(t.data(), t.size(), algs) == Step::NoDevice); }
    { Chip c; c.mboxStuck = true; Amp<Chip> a(c); assert(a.bringUp(t.data(), t.size(), algs) == Step::MboxFailed && c.blocks == 0); }
    { Chip c; Amp<Chip> a(c); assert(a.bringUp(t.data(), t.size() - 1, algs) == Step::TuningFailed); } // nothing played on a bad file
    { Chip c; Amp<Chip> a(c); assert(a.bringUp(t.data(), t.size(), [](uint32_t) -> const Alg * { return nullptr; }) == Step::TuningFailed
                                     && std::count(c.mboxLog.begin(), c.mboxLog.end(), MboxAudioPlay) == 0); }
    { Chip c; c.r[kProtectionStatus] = 1; Amp<Chip> a(c); assert(a.bringUp(t.data(), t.size(), algs) == Step::Ok && a.info.firmwareMissing); }
    if (argc > 1) {  // the real tuning plans cleanly through the amp driver with a made-up algorithm table
        FILE *fp = fopen(argv[1], "rb"); assert(fp);
        std::vector<uint8_t> b(1 << 20); b.resize(fread(b.data(), 1, b.size(), fp)); fclose(fp);
        Alg any{0, 0x100, 0x100};
        Chip c; Amp<Chip> a(c);
        auto st = a.bringUp(b.data(), b.size(), [&](uint32_t id) -> const Alg * { any.id = id; return &any; });
        assert(st == Step::Ok && c.blocks == 34 && c.blockBytes == 5060);
        printf("%s: 34 blocks, 5060 bytes through the amp model\n", argv[1]);
    }
    puts("cs35l56 amp: all passed");
}
