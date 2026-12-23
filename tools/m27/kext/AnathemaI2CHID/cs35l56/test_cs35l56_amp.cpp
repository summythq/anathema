// g++ -std=gnu++17 -fsanitize=address,undefined test_cs35l56_amp.cpp -o /tmp/t && /tmp/t [amp1.bin amp2.bin amp3.bin amp4.bin]
// A model of one CS35L56 on I2C: registers by byte address, the ROM firmware's algorithm list in XM, mailbox that clears,
// a record of every write in order.
#include "cs35l56_amp.h"
#include <algorithm>
#include <cassert>
#include <cstdio>
#include <cstring>
#include <map>
#include <set>
#include <vector>
using namespace cs35l56;

static void put16(std::vector<uint8_t> &v, uint16_t x) { v.push_back(uint8_t(x)); v.push_back(uint8_t(x >> 8)); }
static void put32(std::vector<uint8_t> &v, uint32_t x) { for (int i = 0; i < 4; ++i) v.push_back(uint8_t(x >> (8 * i))); }
static void be(std::vector<uint8_t> &v, uint32_t x) { for (int i = 3; i >= 0; --i) v.push_back(uint8_t(x >> (8 * i))); }

struct Chip {
    std::map<uint32_t, uint32_t> r;
    std::vector<uint8_t> xm;                  // bytes at kXmUnpacked24
    bool ready = true, responds = true, hasResetPin = true, mboxStuck = false;
    unsigned resets = 0, haloAfter = 2, haloReads = 0;
    struct W { uint32_t reg; unsigned len; bool block; };
    std::vector<W> writes;
    std::vector<uint32_t> mboxes;
    bool tripAfterPlay = false;
    // firmware patch model
    bool shut = false, shutdownStuck = false, bootNever = false; unsigned shutdowns = 0, systemResets = 0, patchBlocks = 0, failBlockAt = 0, blockCalls = 0;
    std::vector<uint8_t> xmPatched;           // the algorithm list the chip reports once the patch is in

    Chip() { r[kDevId] = 0x35A56; r[kRevId] = 0xB2; r[kFwVer] = 0x30010; r[kVolumeReg] = 0; r[kMuteReg] = 0; }
    void setAlgs(const std::vector<uint32_t> &ids) {
        xm.clear();
        for (int i = 0; i < 10; ++i) be(xm, i == 9 ? uint32_t(ids.size()) : 0x100 + i);
        for (size_t i = 0; i < ids.size(); ++i) { be(xm, ids[i]); be(xm, 0x01000000); be(xm, 0x100 + 0x40 * i); be(xm, 0x40); be(xm, 0x80 + 0x40 * i); be(xm, 0x40); }
        be(xm, kAlgListEnd);
    }
    bool haveResetPin() { return hasResetPin; }
    void resetPin(bool a) { if (a) { ++resets; responds = true; } }
    void sleepUs(unsigned) {}
    bool read(uint32_t reg, uint32_t &v) {
        if (!responds) return false;
        if (reg == kHaloState) { v = (bootNever && systemResets) ? kHaloShutdown : ++haloReads > haloAfter ? kHaloBootDone : kHaloShutdown; return true; }
        if (reg == kPmCurState && shut && !shutdownStuck) { v = kHaloShutdown; return true; }
        v = r[reg]; return true;
    }
    bool write(uint32_t reg, uint32_t v) {
        if (!responds) return false;
        writes.push_back({reg, 4, false});
        if (reg == kVirtualMbox1) { mboxes.push_back(v); r[reg] = mboxStuck ? v : 0;
            if (v == MboxShutdown) { shut = true; ++shutdowns; }
            if (v == MboxSystemReset) { shut = false; ++systemResets; haloReads = 0; r[reg] = 0; }
            if (v == MboxAudioPlay && tripAfterPlay) r[kProtectionStatus] |= 2;
            return true; }
        r[reg] = v; return true;
    }
    bool readBlock(uint32_t reg, uint8_t *b, uint32_t n) {
        if (!responds || reg < kXmUnpacked24 || reg - kXmUnpacked24 + n > xm.size()) return false;
        memcpy(b, xm.data() + (reg - kXmUnpacked24), n); return true;
    }
    bool writeBlock(uint32_t reg, const uint8_t *, uint32_t n) {
        if (!responds) return false;
        if (failBlockAt && ++blockCalls == failBlockAt) return false;
        writes.push_back({reg, n, true});
        if (shut && !xmPatched.empty() && reg == kXmPacked) xm = xmPatched;     // the patch's first region carries the new list
        if (shut) ++patchBlocks;
        return true;
    }
};

static std::vector<uint8_t> tiny(const char *name, uint32_t alg = 0x9f206) {
    std::vector<uint8_t> v = {'W', 'M', 'D', 'R'}; put32(v, 16); put32(v, 0); put32(v, 0);
    size_t n = strlen(name) + 1;
    put16(v, 0); put16(v, kName); put32(v, 0); put32(v, 0); put32(v, 0); put32(v, uint32_t(n));
    for (size_t i = 0; i < n; ++i) v.push_back(uint8_t(name[i]));
    while (v.size() % 4) v.push_back(0);
    put16(v, 0x10); put16(v, kHaloXmPacked); put32(v, alg); put32(v, 0); put32(v, 0); put32(v, 12);
    for (int i = 0; i < 12; ++i) v.push_back(uint8_t(i));
    return v;
}
static const char *kName1 = "C:\\ProductSetting\\ASUS\\Zenbook\\UM5606\\Tuning_Release\\08212024\\init\\Right_Tweeter (1)-init.bin";

static std::vector<uint8_t> slurp(const char *path) {
    FILE *f = fopen(path, "rb"); assert(f);
    std::vector<uint8_t> v(1 << 20); v.resize(fread(v.data(), 1, v.size(), f)); fclose(f); return v;
}

// a small but well-formed .wmfw: header, sizes, footer, an info text and three memory regions
static std::vector<uint8_t> tinyPatch() {
    std::vector<uint8_t> v = {'W', 'M', 'F', 'W'}; put32(v, 0x28); put16(v, 0x300); v.push_back(4); v.push_back(3);
    for (int i = 0; i < 4; ++i) put32(v, 100 + i);
    put32(v, 0); put32(v, 0); put32(v, 0);                          // footer
    auto region = [&](uint8_t type, uint32_t off, uint32_t len) { put32(v, (uint32_t(type) << 24) | off); put32(v, len); for (uint32_t i = 0; i < len; ++i) v.push_back(uint8_t(i)); };
    region(0xff, 0, 8); region(kHaloXmPacked, 0, 16); region(kAdsp2Xm, 0x20, 8); region(kHaloPmPacked, 0, 20);
    return v;
}

int main(int argc, char **argv0) {
    std::vector<char *> args;
    const char *wmfwPath = nullptr;
    for (int i = 0; i < argc; ++i) {
        size_t n = strlen(argv0[i]);
        if (i && n > 5 && !strcmp(argv0[i] + n - 5, ".wmfw")) wmfwPath = argv0[i]; else args.push_back(argv0[i]);
    }
    argc = int(args.size()); char **argv = args.data();
    auto t = tiny(kName1);
    Options mute;                       // load only
    { Chip c; c.setAlgs({0x9f206, 0x9f222}); Amp<Chip> a(c, 1);
      assert(a.bringUp(t.data(), t.size(), mute) == Step::Ok && c.resets == 0 && !a.info.resetUsed);
      assert(a.info.algs == 2 && a.info.tuningWrites == 1);
      // before the tuning block: mailbox prevent-hibernate, mute, volume -40 dB; after: reinit, and no play
      assert(c.mboxes.size() == 2 && c.mboxes[0] == MboxPreventHibernate && c.mboxes[1] == MboxAudioReinit);
      assert((c.r[kMuteReg] & 1) == 1 && volumeFrom(c.r[kVolumeReg]) == -160);
      size_t blk = 0; while (!c.writes[blk].block) ++blk;
      assert(c.writes[blk].reg == ((kXmPacked + 0x100 * 3) & ~3u) + 0 + 0x10 && c.writes[blk].len == 12);
      for (size_t i = 0; i < blk; ++i) assert(c.writes[i].reg != kAsp1Enables1);
      for (auto &w : c.writes) assert(w.reg != kAsp1Enables1 && w.reg != kAsp1Control1);   // no ASP touch when not playing
      assert(std::count(c.mboxes.begin(), c.mboxes.end(), MboxAudioPlay) == 0); }

    Options play; play.play = true; play.volumeQ2 = 40 * 4;       // asks for +40 dB
    { Chip c; c.setAlgs({0x9f206}); Amp<Chip> a(c, 1);
      assert(a.bringUp(t.data(), t.size(), play) == Step::Ok);
      assert(volumeFrom(c.r[kVolumeReg]) == kMaxVolumeQ2);       // clamped to -30 dB
      assert(c.r[kMuteReg] == 0 && c.mboxes.back() == MboxAudioPlay);
      assert(c.r[kAsp1Data5] == 0x18 && c.r[kAsp1Tx4In] == 0x28 && c.r[kAsp1Control2] == 0x20200200);
      assert(c.r[kAsp1Enables1] == ((1u << kRx1En) | (1u << kRx2En) | (1u << kTx1En)));
      // the mute is cleared last, after the stream and the protection check
      assert(c.writes.back().reg == kMuteReg);
      assert(a.pause() && c.mboxes.back() == MboxAudioPause && (c.r[kMuteReg] & 1)); }
    { Chip c; c.setAlgs({0x9f206}); c.tripAfterPlay = true; Amp<Chip> a(c, 1);
      assert(a.bringUp(t.data(), t.size(), play) == Step::ProtectionTripped && c.mboxes.back() == MboxAudioPause && (c.r[kMuteReg] & 1)); }

    // identity and state gates: nothing written when they fail
    auto noWrites = [](Chip &c) { assert(c.writes.empty()); (void)c; };
    { Chip c; c.setAlgs({0x9f206}); c.r[kDevId] = 0x35A63; Amp<Chip> a(c, 1); assert(a.bringUp(t.data(), t.size(), mute) == Step::WrongDevice); noWrites(c); }
    { Chip c; c.setAlgs({0x9f206}); c.r[kRevId] = 0xA0; Amp<Chip> a(c, 1); assert(a.bringUp(t.data(), t.size(), mute) == Step::WrongRevision); noWrites(c); }
    { Chip c; c.setAlgs({0x9f206}); c.r[kRestrictSts1] = 2; Amp<Chip> a(c, 1); assert(a.bringUp(t.data(), t.size(), mute) == Step::Restricted); noWrites(c); }
    { Chip c; c.setAlgs({0x9f206}); c.haloAfter = 1000000; Amp<Chip> a(c, 1); assert(a.bringUp(t.data(), t.size(), mute) == Step::NotBooted); noWrites(c); }
    // bare ROM (PROTECTION_STATUS bit 0, as on the Zenbook): nothing is written at all
    { Chip c; c.setAlgs({0x9f206}); c.r[kProtectionStatus] = kFirmwareMissing; Amp<Chip> a(c, 1); assert(a.bringUp(t.data(), t.size(), mute) == Step::FirmwareMissing); noWrites(c); }
    // the reset line is used only when the chip is silent
    { Chip c; c.setAlgs({0x9f206}); c.responds = false; Amp<Chip> a(c, 1); assert(a.bringUp(t.data(), t.size(), mute) == Step::Ok && c.resets == 1 && a.info.resetUsed); }
    { Chip c; c.responds = false; c.hasResetPin = false; Amp<Chip> a(c, 1); assert(a.bringUp(t.data(), t.size(), mute) == Step::NoDevice); }
    // wrong tuning file: another laptop, another amp, an algorithm the chip does not list, a damaged file
    { Chip c; c.setAlgs({0x9f206}); Amp<Chip> a(c, 1); auto o = tiny("C:\\X\\UM9999\\Right_Tweeter-init.bin");
      assert(a.bringUp(o.data(), o.size(), mute) == Step::WrongTuning); noWrites(c); }
    { Chip c; c.setAlgs({0x9f206}); Amp<Chip> a(c, 2); assert(a.bringUp(t.data(), t.size(), mute) == Step::WrongTuning); noWrites(c); }   // Right_Tweeter file on the woofer
    // algorithms the ROM does not list are skipped (as Linux cs_dsp does), the rest is written
    { auto t2 = t; put16(t2, 0x10); put16(t2, kHaloXmPacked); put32(t2, 0x777); put32(t2, 0); put32(t2, 0); put32(t2, 12); for (int i = 0; i < 12; ++i) t2.push_back(uint8_t(i));
      Chip c; c.setAlgs({0x9f206}); Amp<Chip> a(c, 1); Step r = a.bringUp(t2.data(), t2.size(), mute);
      assert(r == Step::Ok && a.info.skipped == 1 && a.info.skippedAlg[0] == 0x777 && a.info.tuningWrites == 1); }
    // none of the file's algorithms in the ROM: nothing to load, refused with no writes
    { Chip c; c.setAlgs({0x123456}); Amp<Chip> a(c, 1); assert(a.bringUp(t.data(), t.size(), mute) == Step::TuningFailed); noWrites(c); }
    { Chip c; c.setAlgs({0x9f206}); Amp<Chip> a(c, 1); assert(a.bringUp(t.data(), t.size() - 1, mute) == Step::TuningFailed && a.planResult == Plan::BadFile); noWrites(c); }
    { Chip c; c.setAlgs({0x9f206}); c.xm.back() ^= 0xff; Amp<Chip> a(c, 1); assert(a.bringUp(t.data(), t.size(), mute) == Step::AlgListFailed && a.listResult == ListResult::BadEnd); noWrites(c); }
    { Chip c; c.setAlgs({0x9f206}); c.xm[39] = 0; Amp<Chip> a(c, 1); assert(a.bringUp(t.data(), t.size(), mute) == Step::AlgListFailed && a.listResult == ListResult::BadCount); noWrites(c); }
    { Chip c; c.setAlgs({0x9f206}); c.mboxStuck = true; Amp<Chip> a(c, 1); assert(a.bringUp(t.data(), t.size(), mute) == Step::MboxFailed); }
    assert(volumeBits(-160) == 0xD800 && volumeFrom(0xD800) == -160 && volumeFrom(volumeBits(48)) == 48);
    assert(Amp<Chip>::clampVolume(-1000) == kVolMin && Amp<Chip>::clampVolume(-130) == -130);

    // real tuning files, one per amp, through the model with an algorithm list built from each file
    // ---- chip without the BIOS patch (PROTECTION_STATUS bit 0): the Linux patch sequence ----
    {
        auto patch = tinyPatch();
        Options po = mute; po.patch = patch.data(); po.patchLen = patch.size();
        auto bare = [&](Chip &c) { c.r[kProtectionStatus] = kFirmwareMissing; c.setAlgs({0x9f206}); };
        auto withPatchList = [&](Chip &c) { Chip n; n.setAlgs({0x9f206, 0x9f222, 0x9f22f}); c.xmPatched = n.xm; };
        // no patch given: nothing at all is written
        { Chip c; bare(c); Amp<Chip> a(c, 1); assert(a.bringUp(t.data(), t.size(), mute) == Step::FirmwareMissing && c.writes.empty()); }
        // the whole sequence, in Linux's order
        { Chip c; bare(c); withPatchList(c); Amp<Chip> a(c, 1);
          Step r = a.bringUp(t.data(), t.size(), po);
          assert(r == Step::Ok && a.info.patched && a.info.patchWrites == 3 && a.info.algs == 3 && a.info.tuningWrites == 1);
          assert(c.shutdowns == 1 && c.systemResets == 1);
          std::vector<uint32_t> want = {MboxShutdown, MboxSystemReset, MboxPreventHibernate, MboxAudioReinit};
          assert(c.mboxes == want);
          assert(!(c.r[kProtectionStatus] & kFirmwareMissing));                 // cleared by the host, as Linux does
          assert((c.r[kMuteReg] & 1) == 1 && volumeFrom(c.r[kVolumeReg]) == -160);   // quiet after the reset, not playing
          for (auto &w : c.writes) assert(w.reg != kAsp1Enables1);
          // order: patch blocks and tuning only between shutdown and reset; the mute came first
          size_t first = 0; while (!c.writes[first].block) ++first;
          assert(first >= 2 && c.r[kMuteReg] & 1);
          for (auto &w : c.writes) if (w.block) assert(dspMemory(w.reg, w.len)); }
        // play goes on top of it
        { Chip c; bare(c); withPatchList(c); Amp<Chip> a(c, 1); Options p2 = po; p2.play = true;
          assert(a.bringUp(t.data(), t.size(), p2) == Step::Ok && std::count(c.mboxes.begin(), c.mboxes.end(), MboxAudioPlay) == 1
                 && !(c.r[kMuteReg] & 1)); }
        // a damaged patch is refused before the firmware is touched
        { auto bad = patch; bad[10] = 2; Options o2 = po; o2.patch = bad.data();
          Chip c; bare(c); withPatchList(c); Amp<Chip> a(c, 1);
          assert(a.bringUp(t.data(), t.size(), o2) == Step::PatchFailed && c.shutdowns == 0 && c.mboxes.empty()); }
        { auto bad = patch; bad.resize(bad.size() - 3); Options o2 = po; o2.patchLen = bad.size();
          Chip c; bare(c); Amp<Chip> a(c, 1); assert(a.bringUp(t.data(), t.size(), o2) == Step::PatchFailed && c.shutdowns == 0); }
        // shutdown not confirmed: no patch written
        { Chip c; bare(c); c.shutdownStuck = true; Amp<Chip> a(c, 1);
          assert(a.bringUp(t.data(), t.size(), po) == Step::ShutdownFailed && c.patchBlocks == 0 && c.systemResets == 0); }
        // a write fails half way: the chip stays shut down, no reset into a half-written patch
        { Chip c; bare(c); withPatchList(c); c.failBlockAt = 2; Amp<Chip> a(c, 1);
          assert(a.bringUp(t.data(), t.size(), po) == Step::PatchFailed && c.systemResets == 0 && c.shut); }
        // the tuning does not fit the patched list: nothing reset
        { Chip c; bare(c); Chip n; n.setAlgs({0x123456}); c.xmPatched = n.xm; Amp<Chip> a(c, 1);
          assert(a.bringUp(t.data(), t.size(), po) == Step::TuningFailed && c.systemResets == 0); }
        // never boots again
        { Chip c; bare(c); withPatchList(c); c.bootNever = true; Amp<Chip> a(c, 1);
          assert(a.bringUp(t.data(), t.size(), po) == Step::BootFailed && c.systemResets == 1 && std::count(c.mboxes.begin(), c.mboxes.end(), MboxAudioReinit) == 0); }
        // the real patch from linux-firmware parses completely, every write inside DSP memory
        if (wmfwPath) {
            auto w = slurp(wmfwPath);
            PatchSummary ps; unsigned n = 0;
            PatchPlan pp = planPatch(w.data(), w.size(), [&](const Write &x) { ++n; return dspMemory(x.reg, x.len); }, ps);
            printf("%s: %u regions, %u writes, %u bytes, rev %04x\n", wmfwPath, ps.regions, ps.writes, ps.bytes, ps.rev);
            assert(pp == PatchPlan::Ok && ps.writes == 27 && ps.regions == 70 && ps.bytes > 14280 && n == 27);
            Chip c; bare(c); withPatchList(c); Amp<Chip> a(c, 1); Options o2 = mute; o2.patch = w.data(); o2.patchLen = w.size();
            assert(a.bringUp(t.data(), t.size(), o2) == Step::Ok && a.info.patchWrites == 27);
        }
    }

    for (int i = 1; i < argc; ++i) {
        FILE *fp = fopen(argv[i], "rb"); assert(fp);
        std::vector<uint8_t> b(1 << 20); b.resize(fread(b.data(), 1, b.size(), fp)); fclose(fp);
        std::set<uint32_t> ids;
        forEachBlock(b.data(), b.size(), [&](const Block &k) { if (k.type < 0xf000 && k.alg) ids.insert(k.alg); return true; });
        Chip c; c.setAlgs(std::vector<uint32_t>(ids.begin(), ids.end()));
        Amp<Chip> a(c, unsigned(i));
        Step st = a.bringUp(b.data(), b.size(), mute);
        assert(st == Step::Ok && a.info.tuningWrites == 34 && a.info.algs == ids.size());
        for (auto &w : c.writes) if (w.block) assert(dspMemory(w.reg, w.len));
        printf("%s: loaded (34 writes, %zu algorithms), muted, not playing\n", argv[i], ids.size());
        // the same file on the wrong amp is refused
        Chip d; d.setAlgs(std::vector<uint32_t>(ids.begin(), ids.end())); Amp<Chip> wrong(d, unsigned(i % 4 + 1));
        assert(wrong.bringUp(b.data(), b.size(), mute) == Step::WrongTuning && d.writes.empty());
    }
    puts("cs35l56 amp: all passed");
}
