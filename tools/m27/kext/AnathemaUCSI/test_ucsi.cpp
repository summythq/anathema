// g++ -std=gnu++17 -fsanitize=address,undefined test_ucsi.cpp -o /tmp/t && /tmp/t
// A model of the Zenbook's EC-backed UCSI mailbox: two connectors, port 1 with a 65 W PD charger
// (5/9/15/20 V), port 2 with a DisplayPort alt-mode monitor that we power.
#include "ucsi.h"
#include <cassert>
#include <cstdio>
#include <cstring>
#include <vector>
using namespace ucsi;

struct Ec {
    uint8_t shm[kMailbox] = {};       // what the OS sees
    uint8_t ecCci[4] = {}, ecIn[16] = {};
    bool resetDone = false, busyForever = false, failDsm = false, mute = false;
    unsigned delayPolls = 3, pollsLeft = 0;
    uint16_t notify = 0;
    std::vector<uint8_t> cmds;
    unsigned acks = 0;
    void setCci(uint32_t c) { for (int i = 0; i < 4; ++i) ecCci[i] = uint8_t(c >> (8 * i)); }
    void reply(const uint8_t *m, unsigned n, uint32_t extra = 0) {
        memset(ecIn, 0, 16); if (n) memcpy(ecIn, m, n);
        setCci(kCciComplete | (n << 8) | extra);
    }
    void exec() {
        uint64_t c = 0; for (int i = 0; i < 8; ++i) c |= uint64_t(shm[kControl + i]) << (8 * i);
        uint8_t cmd = c & 0xff; cmds.push_back(cmd);
        pollsLeft = delayPolls;
        unsigned conn = (c >> 16) & 0x7f;
        if (busyForever) { setCci(kCciBusy); return; }
        switch (cmd) {
        case PpmReset: resetDone = true; setCci(kCciReset); break;
        case AckCcCi: ++acks; setCci(kCciAck); pollsLeft = 0; break;
        case SetNotificationEnable: notify = uint16_t(c >> 16); reply(nullptr, 0); break;
        case GetCapability: { uint8_t m[16] = {0x44, 0, 0, 0, 2, 0x0f, 0, 0, 1, 0, 0x20, 0x01, 0x00, 0x03, 0x20, 0x01}; reply(m, 16); break; }
        case GetConnectorCapability: { uint8_t m[2] = {0x04 | 0x20 | 0x40 | 0x80, 0x03}; reply(m, 2); break; }
        case GetConnectorStatus: {
            uint8_t m[9] = {};
            if (conn == 1) {          // PD sink from a charger, 20 V position 4, 3.25 A
                uint16_t f = 3 | 8 | (1 << 5) | (1 << 13);
                m[2] = uint8_t(f); m[3] = uint8_t(f >> 8);
                uint32_t rdo = (4u << 28) | (325u << 10) | 325u;
                for (int i = 0; i < 4; ++i) m[4 + i] = uint8_t(rdo >> (8 * i));
                m[8] = 1;
            } else if (conn == 2) {   // we source 5 V to a monitor in DP alt mode
                uint16_t f = 5 | 8 | 0x10 | (3 << 5) | (2 << 13);
                m[2] = uint8_t(f); m[3] = uint8_t(f >> 8);
            } else { setCci(kCciComplete | kCciError); return; }
            m[0] = 0x40;
            reply(m, 9);
            break;
        }
        case GetPdos: {
            uint32_t p[4] = {(100u << 10) | 300, (180u << 10) | 300, (300u << 10) | 300, (400u << 10) | 325};
            uint8_t m[16]; for (int i = 0; i < 4; ++i) for (int k = 0; k < 4; ++k) m[i * 4 + k] = uint8_t(p[i] >> (8 * k));
            reply(m, 16); break;
        }
        default: setCci(kCciComplete | kCciNotSupported); break;
        }
    }
    // Ppm interface
    void writeMailbox(unsigned off, const uint8_t *d, unsigned n) { assert(off + n <= kMailbox); memcpy(shm + off, d, n); }
    void readMailbox(unsigned off, uint8_t *d, unsigned n) { assert(off + n <= kMailbox); memcpy(d, shm + off, n); }
    bool dsm(DsmFn f) {
        if (failDsm) return false;
        if (f == DsmWrite) { exec(); return true; }   // like the real EC: CCI keeps the old answer until the new one is ready
        if (f == DsmRead) {
            if (mute) return true;
            if (pollsLeft) { --pollsLeft; return true; }   // EC still working: CCI and MESSAGE_IN are still the old ones
            memcpy(shm + kCci, ecCci, 4); memcpy(shm + kMsgIn, ecIn, 16); return true;
        }
        return true;
    }
    void sleepMs(unsigned) {}
};

int main() {
    Ec ec; Client<Ec> c(ec);
    Capability cap;
    assert(c.start(cap) == Result::Ok && ec.resetDone && cap.connectors == 2 && cap.pdVersion == 0x0300 && cap.typecVersion == 0x0120);
    assert(ec.notify == kNotifyAll && (kNotifyAll & 0x100) && !(kNotifyAll & 0x400) && !(kNotifyAll & 0x2000));
    assert(ec.cmds[0] == PpmReset && ec.cmds[1] == SetNotificationEnable && ec.cmds[2] == AckCcCi);

    ConnectorCapability cc;
    assert(c.connectorCapability(1, cc) == Result::Ok && cc.drp && cc.usb3 && cc.altMode && cc.provider && cc.consumer);

    ConnectorStatus s;
    assert(c.status(1, s) == Result::Ok && s.connected && !s.source && s.power == PowerMode::PD && s.partner == Partner::Dfp && s.partnerUsb);
    assert(rdoPosition(s.rdo) == 4 && rdoOperatingmA(s.rdo) == 3250 && s.charging == 1 && s.change == 0x40);
    uint32_t pdo[4]; unsigned n;
    assert(c.partnerSourcePdos(1, pdo, n) == Result::Ok && n == 4);
    Fixed f4 = fixedPdo(pdo[rdoPosition(s.rdo) - 1]);
    assert(f4.isFixed && f4.mV == 20000 && f4.mA == 3250);
    assert(fixedPdo(pdo[0]).mV == 5000 && fixedPdo(0xC0000000u).isFixed == false);
    printf("port 1: %s, %s, %s %u mV %u mA, partner %s\n", s.connected ? "connected" : "empty", s.source ? "source" : "sink",
           powerName(s.power), f4.mV, rdoOperatingmA(s.rdo), partnerName(s.partner));

    assert(c.status(2, s) == Result::Ok && s.connected && s.source && s.power == PowerMode::TypeC3A && s.partnerAltMode && s.partner == Partner::Ufp);
    assert(c.status(3, s) == Result::Error);                 // no such connector: error, acked
    unsigned acks = ec.acks;
    assert(c.run(control(GetCamSupported)) == Result::NotSupported && ec.acks == acks + 1);

    // GET_PDOS control word layout
    uint64_t g = getPdosCmd(2, true, 1, 4, true);
    assert((g & 0xff) == GetPdos && ((g >> 16) & 0x7f) == 2 && ((g >> 23) & 1) && ((g >> 24) & 0xff) == 1 && ((g >> 32) & 3) == 3 && ((g >> 34) & 1));
    assert(ackCmd(true, true) == (uint64_t(AckCcCi) | (3ull << 16)));

    // EC never finishes: timeout (busy reported), and DSM failure
    { Ec e; e.busyForever = true; Client<Ec> k(e); k.timeoutMs = 20; Capability cp; assert(k.start(cp) == Result::Busy); }
    { Ec e; e.mute = true; Client<Ec> k(e); k.timeoutMs = 20; Capability cp; assert(k.start(cp) == Result::Timeout); }
    { Ec e; e.failDsm = true; Client<Ec> k(e); Capability cp; assert(k.start(cp) == Result::DsmFailed); }

    // short capability answers: connector count alone is enough, the versions are optional
    { uint8_t m[16] = {0x44, 0, 0, 0, 2, 0x0f, 0, 0, 1, 0, 0x20, 0x01, 0x00, 0x03, 0x20, 0x01};
      Capability k;
      assert(parseCapability(m, 5, k) && k.connectors == 2 && k.pdVersion == 0 && k.attributes == 0x44);
      assert(parseCapability(m, 14, k) && k.pdVersion == 0x0300 && k.typecVersion == 0);
      assert(parseCapability(m, 16, k) && k.typecVersion == 0x0120);
      assert(!parseCapability(m, 4, k)); }
    // lastCci and the raw answer survive the ack for the log
    assert(c.status(1, s) == Result::Ok && (c.lastCci & kCciComplete) && cciLength(c.lastCci) == 9 && c.lastLen == 9 && c.lastMsg[2] == 0x2b);
    // parsers refuse short or out-of-range data
    uint8_t z[16] = {};
    assert(!parseCapability(z, 15, cap) && !parseCapability(z, 16, cap));  // 0 connectors
    assert(!parseConnectorStatus(z, 8, s));
    z[2] = 7; assert(!parseConnectorStatus(z, 9, s));                       // op mode 7 is reserved
    // _CRS with one Memory32Fixed (as \_SB.UBTC builds it) and the end tag
    const uint8_t crs[] = {0x86, 9, 0, 1, 0x1d, 0x30, 0x0e, 0xfe, 0x00, 0x10, 0, 0, 0x79, 0};
    uint32_t base, len;
    assert(mailboxFromCrs(crs, sizeof crs, base, len) && base == 0xfe0e301d && len == 0x1000);
    const uint8_t crs0[] = {0x86, 9, 0, 1, 0, 0, 0, 0, 0x00, 0x10, 0, 0, 0x79, 0};   // base not filled in
    assert(!mailboxFromCrs(crs0, sizeof crs0, base, len));
    const uint8_t crsShort[] = {0x86, 9, 0, 1};
    assert(!mailboxFromCrs(crsShort, sizeof crsShort, base, len));
    const uint8_t crsIrq[] = {0x22, 0x00, 0x10, 0x86, 9, 0, 1, 0, 0x20, 0, 0, 0x30, 0, 0, 0, 0x79, 0};
    assert(mailboxFromCrs(crsIrq, sizeof crsIrq, base, len) && base == 0x2000 && len == 0x30);
    assert(kDsmUuidBytes[0] == 0xc2 && kDsmUuidBytes[7] == 0x11 && kDsmUuidBytes[15] == 0x8f);
    puts("ucsi: all passed");
}
