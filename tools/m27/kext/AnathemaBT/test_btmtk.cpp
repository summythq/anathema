// Host test: clang++ -std=gnu++17 -fsanitize=address,undefined test_btmtk.cpp -o /tmp/t && /tmp/t
#include "btmtk_wmt.h"
#include <cassert>
#include <cstdio>
#include <cstring>
#include <vector>
using namespace btmtk;

static void put32(std::vector<uint8_t> &v, size_t at, uint32_t x) { for (int i = 0; i < 4; ++i) v[at + i] = uint8_t(x >> (8 * i)); }

// Synthetic container: 2 sections (600 bytes and 250 bytes) after the map.
static std::vector<uint8_t> makeFw(unsigned sections, uint32_t dl0 = 600, uint32_t dl1 = 250) {
    size_t dataAt = kFwHeader + kGlobalDesc + sections * kSecMapEntry;
    std::vector<uint8_t> v(dataAt + 600 + 250, 0);
    put32(v, kFwHeader + 12, sections);
    uint32_t off = uint32_t(dataAt), sizes[2] = {600, 250}, dls[2] = {dl0, dl1};
    for (unsigned i = 0; i < sections; ++i) {
        size_t e = kFwHeader + kGlobalDesc + i * kSecMapEntry;
        put32(v, e, 0x2); put32(v, e + 4, off); put32(v, e + 8, sizes[i]);
        put32(v, e + 12, 0x900000 + i * 0x1000); put32(v, e + 16, dls[i]);
        for (unsigned k = 0; k < sizes[i]; ++k) v[off + k] = uint8_t(i * 100 + k);
        off += sizes[i];
    }
    return v;
}

struct Fake {
    struct Sent { uint8_t op, flag; std::vector<uint8_t> data; };
    std::vector<Sent> sent;
    unsigned progressPolls = 0, sleeps = 0, sleptMs = 0;
    int failAtSend = -1;
    bool sectionDone[2] = {false, false};
    unsigned hdrSeen = 0;
    uint32_t lastReg = 0, lastVal = 0;
    WmtState funcResult = WmtState::OnDone;
    bool wmt(uint8_t op, uint8_t flag, const uint8_t *d, unsigned n, WmtState &st) {
        if (failAtSend >= 0 && int(sent.size()) == failAtSend) return false;
        // The frame must fit one HCI command.
        uint8_t buf[300];
        assert(buildWmt(buf, sizeof buf, op, flag, d, n) == n + 8);
        sent.push_back({op, flag, std::vector<uint8_t>(d, d + n)});
        if (op == PatchDwnld && flag == 0) {
            if (progressPolls) { --progressPolls; st = WmtState::PatchProgress; return true; }
            st = sectionDone[hdrSeen++ % 2] ? WmtState::PatchDone : WmtState::PatchUndone;
            return true;
        }
        st = op == FuncCtrl ? funcResult : WmtState::PatchProgress;
        return true;
    }
    void sleepMs(unsigned ms) { ++sleeps; sleptMs += ms; }
    bool regWrite(uint32_t r, uint32_t v) { lastReg = r; lastVal = v; return true; }
};

int main() {
    // --- container parsing
    auto raw = makeFw(2);
    Firmware fw;
    assert(parseFirmware(raw.data(), raw.size(), fw) && fw.count == 2);
    assert(fw.sec[0].dlAddr == 0x900000 && fw.sec[1].dlAddr == 0x901000 && fw.sec[0].dlSize == 600);
    assert(fw.sec[0].header[0] == 0x00 && fw.sec[0].header[4] == 600 % 256);
    // truncated / hostile containers
    assert(!parseFirmware(raw.data(), 50, fw));
    assert(!parseFirmware(raw.data(), raw.size() - 1, fw)); // last section runs past the end
    auto bad = raw; put32(bad, kFwHeader + 12, 0); assert(!parseFirmware(bad.data(), bad.size(), fw));
    bad = raw; put32(bad, kFwHeader + 12, 17); assert(!parseFirmware(bad.data(), bad.size(), fw));
    bad = raw; put32(bad, kFwHeader + 12, 0xffffffff); assert(!parseFirmware(bad.data(), bad.size(), fw));
    bad = raw; put32(bad, kFwHeader + kGlobalDesc + 4, 0xfffffff0u); assert(!parseFirmware(bad.data(), bad.size(), fw));
    bad = raw; put32(bad, kFwHeader + kGlobalDesc + 16, 601); assert(!parseFirmware(bad.data(), bad.size(), fw)); // dlsize > size
    assert(!parseFirmware(nullptr, 0, fw));

    // --- WMT frame layout: opcode 0xfc6f, dir=1, op, dlen = payload+1, flag
    uint8_t f[300];
    uint8_t pl[3] = {7, 8, 9};
    unsigned n = buildWmt(f, sizeof f, FuncCtrl, 0, pl, 3);
    assert(n == 11 && f[0] == 0x6f && f[1] == 0xfc && f[2] == 8 && f[3] == 1 && f[4] == 6 && f[5] == 4 && f[6] == 0 && f[7] == 0 && f[8] == 7);
    assert(buildWmt(f, sizeof f, 1, 0, pl, 251) == 0);   // too long for one command
    assert(buildWmt(f, 8, 1, 0, pl, 3) == 0);           // output too small

    // --- events and states
    uint8_t ev1[] = {0xe4, 5, 1, 1, 1, 0, 2};            // patch download, flag 2: done
    WmtEvent we;
    assert(parseWmtEvent(ev1, sizeof ev1, we) && we.op == 1 && stateFor(PatchDwnld, we) == WmtState::PatchDone);
    uint8_t ev2[] = {0xe4, 7, 1, 6, 3, 0, 0, 0x04, 0x04}; // func ctrl, status 0x0404 (big endian)
    assert(parseWmtEvent(ev2, sizeof ev2, we) && we.hasStatus && stateFor(FuncCtrl, we) == WmtState::OnDone);
    ev2[7] = 0x04; ev2[8] = 0x20; parseWmtEvent(ev2, sizeof ev2, we); assert(stateFor(FuncCtrl, we) == WmtState::OnProgress);
    ev2[8] = 0x99; parseWmtEvent(ev2, sizeof ev2, we); assert(stateFor(FuncCtrl, we) == WmtState::OnUndone);
    uint8_t ev3[] = {0xe4, 5, 1, 0x17, 1, 0, 2};         // semaphore flag 2: undone
    parseWmtEvent(ev3, sizeof ev3, we); assert(stateFor(Semaphore, we) == WmtState::PatchUndone);
    uint8_t ev4[] = {0x0e, 5, 1, 1, 1, 0, 2};
    assert(!parseWmtEvent(ev4, sizeof ev4, we));         // wrong event code
    assert(!parseWmtEvent(ev1, 6, we));                  // short
    ev1[1] = 9; assert(!parseWmtEvent(ev1, sizeof ev1, we)); // length mismatch

    // --- register read request fields
    assert(regValue(kRegDevId) == 0x7001 && regIndex(kRegDevId) == 0x0200);
    assert(regValue(kRegChipId) == 0x8000 && regIndex(kRegChipId) == 0x0008);

    // --- file name
    char name[96];
    assert(fwName(name, sizeof name, 0x7925, 0) > 0 && !strcmp(name, "mediatek/mt7925/BT_RAM_CODE_MT7925_1_1_hdr.bin"));
    assert(fwName(name, sizeof name, 0x7925, 0x0f) > 0 && !strcmp(name, "mediatek/mt7925/BT_RAM_CODE_MT7925_1_10_hdr.bin"));
    assert(fwName(name, 10, 0x7925, 0) < 0);             // too small a buffer
    assert(fwName(name, sizeof name, 0x1234, 0) < 0);

    assert(parseFirmware(raw.data(), raw.size(), fw)); // the failed parses above cleared fw
    // --- download: both sections need data, chunked 250 with START/CONTINUE/END
    {
        Fake t;
        auto r = downloadPatch<Fake>(fw, t, 0x7925);
        assert(r.step == Download<Fake>::Ok);
        // section 0: header + 3 chunks (250,250,100); section 1: header + 1 chunk (250)
        assert(t.sent.size() == 2 + 3 + 1);
        assert(t.sent[0].flag == 0 && t.sent[0].data.size() == 1 + kDlHeader && t.sent[0].data[0] == 0);
        assert(t.sent[1].flag == PktStart && t.sent[2].flag == PktContinue && t.sent[3].flag == PktEnd);
        assert(t.sent[1].data.size() == 250 && t.sent[3].data.size() == 100);
        assert(t.sent[1].data[1] == 1 && t.sent[2].data[0] == uint8_t(250) && t.sent[3].data[99] == uint8_t(599));
        assert(t.sent[4].flag == 0 && t.sent[5].flag == PktStart && t.sent[5].data.size() == 250);
        assert(t.sleptMs == 120);
        assert(enableBluetooth(t) && t.lastReg == kRegEpRstOpt && t.lastVal == 0x00010001);
        assert(t.sent.back().op == FuncCtrl && t.sent.back().data.size() == 1 && t.sent.back().data[0] == 1);
        t.funcResult = WmtState::OnUndone; assert(!enableBluetooth(t));
    }
    // section already installed on the device: its data is not sent
    {
        Fake t; t.sectionDone[0] = true;
        auto r = downloadPatch<Fake>(fw, t, 0x7925);
        assert(r.step == Download<Fake>::Ok && t.sent.size() == 2 + 1);
    }
    // PROGRESS is polled with 100 ms sleeps, at most 20 times
    {
        Fake t; t.progressPolls = 5;
        assert(downloadPatch<Fake>(fw, t, 0x7925).step == Download<Fake>::Ok && t.sleptMs == 5 * 100 + 120);
        Fake u; u.progressPolls = 1000;
        auto r = downloadPatch<Fake>(fw, u, 0x7925);
        assert(r.step == Download<Fake>::Timeout && r.section == 0 && u.sent.size() == 21);
    }
    // a failing transfer stops at once and names the step and section
    {
        Fake t; t.failAtSend = 2;
        auto r = downloadPatch<Fake>(fw, t, 0x7925);
        assert(r.step == Download<Fake>::SectionData && r.section == 0 && t.sent.size() == 2);
        Fake u; u.failAtSend = 0;
        assert(downloadPatch<Fake>(fw, u, 0x7925).step == Download<Fake>::SectionHeader);
    }
    // zero-size section is skipped; MT6639 skips sections whose mode byte is not 1
    {
        auto z = makeFw(2, 0, 250); Firmware f2; assert(parseFirmware(z.data(), z.size(), f2));
        Fake t; assert(downloadPatch<Fake>(f2, t, 0x7925).step == Download<Fake>::Ok && t.sent.size() == 2);
        Fake u; assert(downloadPatch<Fake>(fw, u, 0x6639).step == Download<Fake>::Ok && u.sent.empty());
    }
    puts("btmtk: all passed");
    return 0;
}
