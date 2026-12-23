// Host test of the USB control-transfer path against a model of the MT7925 Bluetooth function.
//   g++ -std=gnu++17 -fsanitize=address,undefined test_btmtk_usb.cpp -o /tmp/t && /tmp/t [BT_RAM_CODE_MT7925_1_1_hdr.bin]
// With the real firmware file the model checks that every byte of every section reaches the
// download address the container names.
#include "btmtk_wmt.h"
#include <cassert>
#include <cstdio>
#include <cstring>
#include <map>
#include <vector>
using namespace btmtk;

struct Mt7925Bt {
    std::map<uint32_t, uint32_t> regs{{kRegChipId, 0}, {kRegDevId, 0x7925}, {kRegFwVersion, 0}, {kRegFwFlavor, 0}};
    std::vector<uint8_t> pendingEvent;
    unsigned emptyPolls = 2, pollsLeft = 0;
    std::map<uint32_t, std::vector<uint8_t>> mem;   // dlAddr -> bytes received
    uint32_t curAddr = 0, curSize = 0; bool inSection = false;
    unsigned headers = 0, packets = 0, sleeps = 0;
    bool btOn = false, wrongOp = false, dropEvents = false;
    std::vector<uint32_t> installed;                // sections the ROM already has

    void event(uint8_t op, uint8_t flag, int status = -1) {
        pendingEvent = {0xe4, 0, 1, op, 1, 0, flag};
        if (status >= 0) { pendingEvent.push_back(uint8_t(status >> 8)); pendingEvent.push_back(uint8_t(status)); pendingEvent[5] = 0; }
        pendingEvent[1] = uint8_t(pendingEvent.size() - 2);
        if (wrongOp) pendingEvent[3] ^= 0x40;
        pollsLeft = emptyPolls;
    }
    void hci(const uint8_t *c, uint16_t n) {
        assert(n >= 8 && c[0] == 0x6f && c[1] == 0xfc && c[2] == n - 3 && c[3] == 1);
        uint8_t op = c[4], flag = c[7];
        unsigned dlen = c[5] | (c[6] << 8);
        assert(dlen == n - 7u);
        const uint8_t *p = c + 8; unsigned len = n - 8;
        if (op == PatchDwnld && flag == 0) {
            assert(len == 1 + kDlHeader && p[0] == 0);
            ++headers;
            curAddr = le32(p + 1); curSize = le32(p + 5);
            bool have = false; for (auto a : installed) have |= a == curAddr;
            inSection = !have;
            event(op, have ? 2 : 0);
        } else if (op == PatchDwnld) {
            assert(inSection && len <= kChunk);
            auto &m = mem[curAddr];
            if (flag == PktStart) assert(m.empty());
            m.insert(m.end(), p, p + len);
            ++packets;
            if (m.size() == curSize) { assert(flag == PktEnd || (flag == PktStart && len == curSize)); inSection = false; }
            else assert(flag != PktEnd);
            event(op, 1);
        } else if (op == FuncCtrl) {
            assert(len == 1 && p[0] == 1);
            assert(regs[kRegEpRstOpt] == kEpRstInOutOpt); // reset option written before BT on
            btOn = true;
            event(op, 0, 0x404);
        } else assert(!"unexpected wmt op");
    }
    bool ctrl(uint8_t type, uint8_t req, uint16_t value, uint16_t index, uint8_t *buf, uint16_t len, uint16_t &actual) {
        uint32_t reg = (uint32_t(value) << 16) | index;
        if (type == kReqHciCmdType && req == kReqHciCmd) { hci(buf, len); actual = len; return true; }
        if (type == kReqWmtEvtType && req == kReqWmtEvt) {
            assert(value == 0x30 && index == 0 && len == 64);
            if (dropEvents || pendingEvent.empty() || pollsLeft) { if (pollsLeft) --pollsLeft; actual = 0; return true; }
            memcpy(buf, pendingEvent.data(), pendingEvent.size()); actual = uint16_t(pendingEvent.size());
            pendingEvent.clear(); return true;
        }
        if (type == kReqRegReadType && req == kRegReadRequest) {
            assert(len == 4); uint32_t v = regs[reg];
            for (int i = 0; i < 4; ++i) buf[i] = uint8_t(v >> (8 * i));
            actual = 4;
            return true;
        }
        if (type == kReqUhwWriteType && req == kReqUhwWrite) { assert(len == 4); regs[reg] = le32(buf); actual = 4; return true; }
        return false;
    }
    void sleepMs(unsigned) { ++sleeps; }
};

static std::vector<uint8_t> synthetic() {
    // three sections: 1000, 250, 1 bytes
    unsigned sizes[3] = {1000, 250, 1};
    size_t at = kFwHeader + kGlobalDesc + 3 * kSecMapEntry;
    std::vector<uint8_t> v(at + 1251);
    auto p32 = [&](size_t o, uint32_t x) { for (int i = 0; i < 4; ++i) v[o + i] = uint8_t(x >> (8 * i)); };
    p32(kFwHeader + 12, 3);
    uint32_t off = uint32_t(at);
    for (unsigned i = 0; i < 3; ++i) {
        size_t e = kFwHeader + kGlobalDesc + i * kSecMapEntry;
        p32(e + 4, off); p32(e + 8, sizes[i]); p32(e + 12, 0x900000 + 0x10000 * i); p32(e + 16, sizes[i]);
        for (unsigned k = 0; k < sizes[i]; ++k) v[off + k] = uint8_t(k * 7 + i);
        off += sizes[i];
    }
    return v;
}

static void checkAll(const std::vector<uint8_t> &fwb, const char *what) {
    Mt7925Bt dev; UsbWmt<Mt7925Bt> w(dev);
    ChipId id; unsigned failed;
    auto st = setup(w, fwb.data(), fwb.size(), id, failed);
    assert(st == SetupStep::Ok && id.dev == 0x7925 && dev.btOn);
    Firmware fw; assert(parseFirmware(fwb.data(), fwb.size(), fw));
    unsigned want = 0;
    for (unsigned i = 0; i < fw.count; ++i) {
        const auto &s = fw.sec[i];
        if (!s.dlSize) continue;
        ++want;
        auto it = dev.mem.find(s.dlAddr);
        assert(it != dev.mem.end() && it->second.size() == s.dlSize);
        assert(!memcmp(it->second.data(), fwb.data() + s.offset, s.dlSize));
    }
    assert(dev.headers == want);
    printf("%s: %u sections, %u data packets, %zu bytes, ok\n", what, fw.count, dev.packets, fwb.size());
}

int main(int argc, char **argv) {
    auto syn = synthetic();
    checkAll(syn, "synthetic");
    char name[96]; fwName(name, sizeof name, 0x7925, 0); assert(!strcmp(name, "mediatek/mt7925/BT_RAM_CODE_MT7925_1_1_hdr.bin"));

    // wrong chip is refused before anything is sent
    { Mt7925Bt d; d.regs[kRegDevId] = 0x7961; UsbWmt<Mt7925Bt> w(d); ChipId id; unsigned f;
      assert(setup(w, syn.data(), syn.size(), id, f) == SetupStep::WrongChip && d.headers == 0); }
    // device never answers: the exchange gives up after the 10 s budget (1 ms polls)
    { Mt7925Bt d; d.dropEvents = true; UsbWmt<Mt7925Bt> w(d); ChipId id; unsigned f;
      assert(setup(w, syn.data(), syn.size(), id, f) == SetupStep::Download && f == 0 && d.sleeps >= kWmtTimeoutMs); }
    // an event for another op fails the exchange (as Linux does with -EIO)
    { Mt7925Bt d; d.wrongOp = true; UsbWmt<Mt7925Bt> w(d); ChipId id; unsigned f;
      assert(setup(w, syn.data(), syn.size(), id, f) == SetupStep::Download && w.stale == 1); }
    // section the ROM already holds is not sent again
    { Mt7925Bt d; d.installed = {0x910000}; UsbWmt<Mt7925Bt> w(d); ChipId id; unsigned f;
      assert(setup(w, syn.data(), syn.size(), id, f) == SetupStep::Ok && !d.mem.count(0x910000) && d.mem.count(0x920000)); }
    // corrupt container is refused before the download starts
    { auto bad = syn; bad.resize(bad.size() - 1); Mt7925Bt d; UsbWmt<Mt7925Bt> w(d); ChipId id; unsigned f;
      assert(setup(w, bad.data(), bad.size(), id, f) == SetupStep::Firmware && d.headers == 0); }

    if (argc > 1) {
        FILE *fp = fopen(argv[1], "rb"); assert(fp);
        std::vector<uint8_t> b; uint8_t buf[65536]; size_t n;
        while ((n = fread(buf, 1, sizeof buf, fp))) b.insert(b.end(), buf, buf + n);
        fclose(fp);
        checkAll(b, argv[1]);
    }
    puts("btmtk usb: all passed");
}
