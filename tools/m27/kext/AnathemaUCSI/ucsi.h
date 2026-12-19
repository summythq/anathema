#pragma once
// USB Type-C Connector System Software Interface (UCSI 1.x) over the ACPI mailbox, host-testable.
// Zenbook S16 UM5606WA: \_SB.UBTC (_HID USBC000, _CID PNP0CA0), two connectors CR01/CR02 (the two USB4
// Type-C ports), a 0x30-byte mailbox (VERSION, CCI, CONTROL, MESSAGE_IN, MESSAGE_OUT) in memory named by _CRS.
// _DSM 6f8398c2-7ca4-11e4-ad36-631042b5008f: function 1 copies MESSAGE_OUT and CONTROL to the embedded
// controller (runs the command), function 2 copies CCI and MESSAGE_IN back. The EC answers through its query
// method _QD4, which refreshes the shadow and calls Notify(UBTC, 0x80); that runs now that the EC poller does. We still
// poll function 2, which is safe next to the Notify; the mailbox in memory is only a shadow of the EC's.
// Layout and bit fields from the UCSI 1.2 specification (and Linux drivers/usb/typec/ucsi/ucsi.h).
#include <stdint.h>
#include <stddef.h>

namespace ucsi {

constexpr unsigned kVersion = 0x00, kCci = 0x04, kControl = 0x08, kMsgIn = 0x10, kMsgOut = 0x20, kMailbox = 0x30;
constexpr const char *kDsmUuid = "6f8398c2-7ca4-11e4-ad36-631042b5008f";
// The same UUID as ACPI ToUUID lays it out in a buffer (first three fields little-endian).
constexpr uint8_t kDsmUuidBytes[16] = {0xc2, 0x98, 0x83, 0x6f, 0xa4, 0x7c, 0xe4, 0x11,
                                       0xad, 0x36, 0x63, 0x10, 0x42, 0xb5, 0x00, 0x8f};
enum DsmFn : unsigned { DsmQuery = 0, DsmWrite = 1, DsmRead = 2 };

enum Cmd : uint8_t {
    PpmReset = 0x01, Cancel = 0x02, ConnectorReset = 0x03, AckCcCi = 0x04, SetNotificationEnable = 0x05,
    GetCapability = 0x06, GetConnectorCapability = 0x07, GetAlternateModes = 0x0c, GetCamSupported = 0x0d,
    GetCurrentCam = 0x0e, GetPdos = 0x10, GetCableProperty = 0x11, GetConnectorStatus = 0x12, GetErrorStatus = 0x13,
};

// CCI
inline unsigned cciConnectorChange(uint32_t c) { return (c >> 1) & 0x7f; }
inline unsigned cciLength(uint32_t c) { return (c >> 8) & 0xff; }
constexpr uint32_t kCciNotSupported = 1u << 25, kCciCancel = 1u << 26, kCciReset = 1u << 27, kCciBusy = 1u << 28,
                   kCciAck = 1u << 29, kCciError = 1u << 30, kCciComplete = 1u << 31;

// SET_NOTIFICATION_ENABLE bits (command complete, external supply, power op mode, capability changes,
// PDO change, connect, partner, battery, error).
constexpr uint16_t kNotifyAll = 0x01 | 0x02 | 0x04 | 0x20 | 0x40 | 0x80 | 0x100 | 0x200 | 0x800 | 0x1000 | 0x4000 | 0x8000;

inline uint64_t control(uint8_t cmd, uint64_t specific = 0) { return uint64_t(cmd) | (specific << 16); }
inline uint64_t connectorCmd(uint8_t cmd, unsigned connector, uint64_t more = 0) {
    return control(cmd, (connector & 0x7f) | (more << 7));
}
inline uint64_t ackCmd(bool connectorChange, bool commandComplete) {
    return control(AckCcCi, (connectorChange ? 1 : 0) | (commandComplete ? 2 : 0));
}
// GET_PDOS: connector, partner (else our own), offset, count (1-4), source (else sink) capabilities.
inline uint64_t getPdosCmd(unsigned connector, bool partner, unsigned offset, unsigned count, bool source) {
    uint64_t s = (connector & 0x7f) | (uint64_t(partner) << 7) | (uint64_t(offset & 0xff) << 8) |
                 (uint64_t((count - 1) & 3) << 16) | (uint64_t(source) << 18);
    return control(GetPdos, s);
}

inline uint32_t le32(const uint8_t *p);
// The mailbox address from _CRS: the first Memory32Fixed (large item 0x86, length 9). Returns false when there
// is none, or its length is shorter than the mailbox.
inline bool mailboxFromCrs(const uint8_t *r, size_t n, uint32_t &base, uint32_t &len) {
    for (size_t p = 0; p < n;) {
        uint8_t t = r[p];
        if (t == 0x79) return false;                     // end tag
        if (t & 0x80) {                                  // large item: tag, le16 length
            if (n - p < 3) return false;
            size_t l = r[p + 1] | (r[p + 2] << 8);
            if (l > n - p - 3) return false;
            if (t == 0x86 && l == 9) {
                base = le32(r + p + 4); len = le32(r + p + 8);
                return base != 0 && len >= kMailbox;
            }
            p += 3 + l;
        } else p += 1 + (t & 7);                         // small item
    }
    return false;
}
inline uint32_t le32(const uint8_t *p) { return p[0] | (p[1] << 8) | (p[2] << 16) | (uint32_t(p[3]) << 24); }
inline uint16_t le16(const uint8_t *p) { return uint16_t(p[0] | (p[1] << 8)); }

struct Capability {
    uint32_t attributes; unsigned connectors, features, altModes; uint16_t bcVersion, pdVersion, typecVersion;
};
// bmAttributes (0-3) and bNumConnectors (4) are required; the optional features, alternate-mode count and the three
// version fields (bytes 10, 12, 14) are read only when the answer is long enough, else left 0.
inline bool parseCapability(const uint8_t *m, unsigned n, Capability &c) {
    c = Capability{};
    if (n < 5) return false;
    c.attributes = le32(m); c.connectors = m[4];
    if (n >= 6) c.features = m[5];
    if (n >= 9) c.altModes = m[8];
    if (n >= 12) c.bcVersion = le16(m + 10);
    if (n >= 14) c.pdVersion = le16(m + 12);
    if (n >= 16) c.typecVersion = le16(m + 14);
    return c.connectors >= 1 && c.connectors <= 127;
}

struct ConnectorCapability { uint8_t opMode, flags; bool dfp, ufp, drp, usb2, usb3, altMode, provider, consumer; };
inline bool parseConnectorCapability(const uint8_t *m, unsigned n, ConnectorCapability &c) {
    if (n < 2) return false;
    c.opMode = m[0]; c.flags = m[1];
    c.dfp = m[0] & 1; c.ufp = m[0] & 2; c.drp = m[0] & 4; c.usb2 = m[0] & 0x20; c.usb3 = m[0] & 0x40; c.altMode = m[0] & 0x80;
    c.provider = m[1] & 1; c.consumer = m[1] & 2;
    return true;
}

enum class PowerMode { None, UsbDefault, BC, PD, TypeC1A5, TypeC3A };
enum class Partner { None, Dfp, Ufp, PoweredCableNoUfp, PoweredCableUfp, Debug, Audio };
struct ConnectorStatus {
    uint16_t change;
    PowerMode power;
    bool connected, source;   // source: we supply power (provider)
    bool partnerUsb, partnerAltMode;
    Partner partner;
    uint32_t rdo;
    unsigned charging;        // 0 not charging, 1 nominal, 2 slow, 3 trickle
};
inline bool parseConnectorStatus(const uint8_t *m, unsigned n, ConnectorStatus &s) {
    if (n < 9) return false;
    uint16_t f = le16(m + 2);
    unsigned pm = f & 7, pt = (f >> 13) & 7, pf = (f >> 5) & 0xff;
    if (pm > 5 || pt > 6) return false;
    s.change = le16(m);
    s.power = PowerMode(pm);
    s.connected = f & 8; s.source = f & 0x10;
    s.partnerUsb = pf & 1; s.partnerAltMode = pf & 2;
    s.partner = Partner(pt);
    s.rdo = le32(m + 4);
    s.charging = m[8] & 3;
    return true;
}

// Fixed-supply PDO and RDO (USB PD): voltage in 50 mV units, currents in 10 mA units.
struct Fixed { bool isFixed; unsigned mV, mA; };
inline Fixed fixedPdo(uint32_t pdo) {
    if (pdo >> 30) return {false, 0, 0};
    return {true, ((pdo >> 10) & 0x3ff) * 50, (pdo & 0x3ff) * 10};
}
inline unsigned rdoPosition(uint32_t rdo) { return (rdo >> 28) & 7; }
inline unsigned rdoOperatingmA(uint32_t rdo) { return ((rdo >> 10) & 0x3ff) * 10; }

// ---- the command loop ----------------------------------------------------------------
// Ppm: void writeMailbox(unsigned off, const uint8_t*, unsigned); void readMailbox(unsigned off, uint8_t*, unsigned);
//      bool dsm(DsmFn); void sleepMs(unsigned).
enum class Result { Ok, DsmFailed, Timeout, Busy, Error, NotSupported, Short };
template <class Ppm>
class Client {
public:
    explicit Client(Ppm &p) : ppm(p) {}
    unsigned pollMs = 2, timeoutMs = 1000, settleMs = 5;   // settleMs: a stale ack bit can end the ack wait early
    uint32_t lastCci = 0;          // CCI that ended the last command (not the one the ack produced)
    uint8_t lastMsg[16] = {};      // MESSAGE_IN as read for the last command, and how many bytes were valid
    unsigned lastLen = 0;
    unsigned pendingChange = 0;    // connector change seen on any CCI, for the caller to look at

    Result run(uint64_t ctl, uint8_t *in = nullptr, unsigned cap = 0, unsigned *got = nullptr) {
        uint8_t c[8];
        for (int i = 0; i < 8; ++i) c[i] = uint8_t(ctl >> (8 * i));
        ppm.writeMailbox(kControl, c, 8);
        if (!ppm.dsm(DsmWrite)) return Result::DsmFailed;
        bool reset = (ctl & 0xff) == PpmReset;
        for (unsigned t = 0;; t += pollMs) {
            if (!ppm.dsm(DsmRead)) return Result::DsmFailed;
            uint8_t b[4]; ppm.readMailbox(kCci, b, 4);
            lastCci = le32(b);
            if (cciConnectorChange(lastCci)) pendingChange = cciConnectorChange(lastCci);
            // The EC leaves the previous answer in CCI until it has the next one, so only the bit that belongs to
            // this command ends the wait: reset-complete for a PPM reset, ack-complete for ACK_CC_CI, command-complete
            // (or error / not-supported) for the rest. Taking any completion bit made GET_CAPABILITY end at once on the
            // ack-complete left by the previous command's acknowledgement, with no data (seen on the Zenbook: CCI 20000000).
            const uint32_t done = reset ? kCciReset : (ctl & 0xff) == AckCcCi ? kCciAck
                                                                                : (kCciComplete | kCciError | kCciNotSupported);
            if (lastCci & done) break;
            if (t >= timeoutMs) return (lastCci & kCciBusy) ? Result::Busy : Result::Timeout;
            ppm.sleepMs(pollMs);
        }
        if (reset) return Result::Ok;
        if (lastCci & kCciNotSupported) return ack(), Result::NotSupported;
        if (lastCci & kCciError) return ack(), Result::Error;
        unsigned len = cciLength(lastCci);
        lastLen = len;
        for (unsigned i = 0; i < 16; ++i) lastMsg[i] = 0;
        if (got) *got = 0;
        if (in && cap) {
            unsigned n = len < cap ? len : cap;
            if (n > 16) n = 16;
            ppm.readMailbox(kMsgIn, in, n);
            for (unsigned i = 0; i < n; ++i) lastMsg[i] = in[i];
            if (got) *got = n;
        }
        if ((ctl & 0xff) == AckCcCi) return Result::Ok;
        return ack() ? Result::Ok : Result::DsmFailed;
    }

    // Reset, then enable notifications; returns the capability on success.
    Result start(Capability &cap) {
        Result r = run(control(PpmReset));
        if (r != Result::Ok) return r;
        if ((r = run(control(SetNotificationEnable, kNotifyAll))) != Result::Ok) return r;
        uint8_t m[16]; unsigned n = 0;
        if ((r = run(control(GetCapability), m, sizeof m, &n)) != Result::Ok) return r;
        return parseCapability(m, n, cap) ? Result::Ok : Result::Short;
    }
    Result status(unsigned connector, ConnectorStatus &s) {
        uint8_t m[16]; unsigned n = 0;
        Result r = run(connectorCmd(GetConnectorStatus, connector), m, sizeof m, &n);
        if (r != Result::Ok) return r;
        return parseConnectorStatus(m, n, s) ? Result::Ok : Result::Short;
    }
    Result connectorCapability(unsigned connector, ConnectorCapability &c) {
        uint8_t m[16]; unsigned n = 0;
        Result r = run(connectorCmd(GetConnectorCapability, connector), m, sizeof m, &n);
        if (r != Result::Ok) return r;
        return parseConnectorCapability(m, n, c) ? Result::Ok : Result::Short;
    }
    // Partner source PDOs (what a charger offers), up to 4.
    Result partnerSourcePdos(unsigned connector, uint32_t (&pdo)[4], unsigned &count) {
        uint8_t m[16]; unsigned n = 0;
        count = 0;
        Result r = run(getPdosCmd(connector, true, 0, 4, true), m, sizeof m, &n);
        if (r != Result::Ok) return r;
        for (unsigned i = 0; i + 4 <= n && count < 4; i += 4) pdo[count++] = le32(m + i);
        return Result::Ok;
    }
private:
    bool ack() {
        uint64_t a = ackCmd(false, true);
        uint8_t c[8];
        for (int i = 0; i < 8; ++i) c[i] = uint8_t(a >> (8 * i));
        ppm.writeMailbox(kControl, c, 8);
        if (!ppm.dsm(DsmWrite)) return false;
        for (unsigned t = 0; t <= timeoutMs; t += pollMs) {
            if (!ppm.dsm(DsmRead)) return false;
            uint8_t b[4]; ppm.readMailbox(kCci, b, 4);
            if (le32(b) & kCciAck) { ppm.sleepMs(settleMs); return true; }
            ppm.sleepMs(pollMs);
        }
        return false;
    }
    Ppm &ppm;
};

// One line per connector for the log, e.g. "port 1: connected, sink, PD 20000 mV 3250 mA, partner DFP usb alt".
inline const char *partnerName(Partner p) {
    static const char *n[] = {"none", "DFP", "UFP", "powered cable", "powered cable+UFP", "debug accessory", "audio adapter"};
    return n[unsigned(p)];
}
inline const char *powerName(PowerMode p) {
    static const char *n[] = {"-", "USB default", "BC 1.2", "PD", "Type-C 1.5A", "Type-C 3A"};
    return n[unsigned(p)];
}
} // namespace ucsi
