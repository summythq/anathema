#pragma once
// MediaTek Bluetooth (USB 13d3:3608, MT7925 combo) controller setup, host-testable.
// Follows Linux drivers/bluetooth/btmtk.c (ISC / GPL-2.0 interface description, written
// from the documented wire format, no code copied): firmware container, WMT frames over
// HCI vendor opcode 0xfc6f, and the order of the calls. No USB or IOKit types here.
#include <stdint.h>
#include <stddef.h>

namespace btmtk {

constexpr unsigned kFwHeader = 32;          // MTK_FW_ROM_PATCH_HEADER_SIZE
constexpr unsigned kGlobalDesc = 64;        // global descriptor area after the header
constexpr unsigned kSecMapEntry = 64;       // one section map entry
constexpr unsigned kSecCommon = 12;         // sectype, secoffset, secsize (u32 each)
constexpr unsigned kDlHeader = 52;          // bytes of bin_info_spec sent as download header
constexpr unsigned kChunk = 250;            // data bytes per WMT patch download packet
constexpr unsigned kHciWmtOpcode = 0xfc6f;
constexpr unsigned kHciEvWmt = 0xe4;
constexpr unsigned kMaxWmtCmd = 255;

enum WmtOp : uint8_t { PatchDwnld = 1, Test = 2, Wakeup = 3, Hif = 4, FuncCtrl = 6, Rst = 7,
                       Register = 8, Semaphore = 0x17, CbmcuDwnld = 0x58 };
enum PktFlag : uint8_t { PktStart = 1, PktContinue = 2, PktEnd = 3 };
enum class WmtState { Invalid, PatchUndone, PatchProgress, PatchDone, OnUndone, OnDone, OnProgress };

// Vendor register reads over the control pipe (request 0x63): value = reg >> 16, index = reg & 0xffff.
constexpr uint8_t kRegReadRequest = 0x63;
constexpr uint32_t kRegChipId = 0x80000008, kRegDevId = 0x70010200, kRegFwVersion = 0x80021004,
                   kRegFwFlavor = 0x70010020, kRegEpRstOpt = 0x74011890;
constexpr uint32_t kEpRstInOutOpt = 0x00010001;
inline uint16_t regValue(uint32_t reg) { return uint16_t(reg >> 16); }
inline uint16_t regIndex(uint32_t reg) { return uint16_t(reg & 0xffff); }

inline uint32_t le32(const uint8_t *p) { return p[0] | (p[1] << 8) | (p[2] << 16) | (uint32_t(p[3]) << 24); }
inline uint16_t le16(const uint8_t *p) { return uint16_t(p[0] | (p[1] << 8)); }

// ---- firmware file -------------------------------------------------------------------
struct Section {
    uint32_t type, offset, size;     // location of the data in the file
    uint8_t header[kDlHeader];       // bin_info_spec, sent as the section's download header
    uint32_t dlAddr, dlSize, dlMode; // decoded from header: dlAddr, dlsize, dlmodecrctype
};
struct Firmware {
    const uint8_t *bytes = nullptr;
    size_t size = 0;
    unsigned count = 0;
    static constexpr unsigned kMaxSections = 16;
    Section sec[kMaxSections];
};

// Validates every offset against the file size before it is trusted. A section with
// dlsize 0 is kept (the loader skips it) but its data range must still be inside the file.
inline bool parseFirmware(const uint8_t *b, size_t n, Firmware &fw) {
    fw = Firmware{};
    if (!b || n < kFwHeader + kGlobalDesc) return false;
    // global descriptor: patch_ver u32, sub_sys u32, feature_opt u32, section_num u32
    uint32_t num = le32(b + kFwHeader + 12);
    if (!num || num > Firmware::kMaxSections) return false;
    size_t mapEnd = kFwHeader + kGlobalDesc + size_t(num) * kSecMapEntry;
    if (mapEnd > n) return false;
    fw.bytes = b; fw.size = n; fw.count = num;
    for (unsigned i = 0; i < num; ++i) {
        const uint8_t *e = b + kFwHeader + kGlobalDesc + size_t(i) * kSecMapEntry;
        Section &s = fw.sec[i];
        s.type = le32(e); s.offset = le32(e + 4); s.size = le32(e + 8);
        for (unsigned k = 0; k < kDlHeader; ++k) s.header[k] = e[kSecCommon + k];
        s.dlAddr = le32(e + kSecCommon); s.dlSize = le32(e + kSecCommon + 4);
        s.dlMode = le32(e + kSecCommon + 20); // dlmodecrctype follows dlAddr,dlsize,seckeyidx,alignlen,sectype
        if (s.offset > n || s.size > n - s.offset) return false;
        if (s.dlSize > s.size) return false;
    }
    return true;
}

// ---- WMT frames ------------------------------------------------------------------------
// HCI command: opcode 0xfc6f, then dir(1) op dlen(le16 = payload+1) flag, then payload.
// Returns the HCI parameter bytes (after the 3-byte HCI command header) in out, or 0.
inline unsigned buildWmt(uint8_t *out, size_t cap, uint8_t op, uint8_t flag, const uint8_t *data, unsigned len) {
    if (len + 5 > kMaxWmtCmd || cap < len + 5u + 3u) return 0;
    uint8_t *p = out;
    *p++ = kHciWmtOpcode & 0xff; *p++ = kHciWmtOpcode >> 8;
    *p++ = uint8_t(len + 5);
    *p++ = 1; *p++ = op;
    uint16_t dlen = uint16_t(len + 1);
    *p++ = dlen & 0xff; *p++ = dlen >> 8;
    *p++ = flag;
    for (unsigned i = 0; i < len; ++i) *p++ = data[i];
    return unsigned(p - out);
}

struct WmtEvent { uint8_t op, flag; bool hasStatus; uint16_t status; };
// Event 0xe4: hci header (code, len) + dir op dlen(le16) flag [status be16].
inline bool parseWmtEvent(const uint8_t *e, unsigned n, WmtEvent &ev) {
    if (!e || n < 7 || e[0] != kHciEvWmt || e[1] + 2u != n) return false;
    ev.op = e[3]; ev.flag = e[6];
    ev.hasStatus = n >= 9;
    ev.status = ev.hasStatus ? uint16_t((e[7] << 8) | e[8]) : 0;
    return true;
}
inline WmtState stateFor(uint8_t op, const WmtEvent &ev) {
    switch (op) {
    case Semaphore: return ev.flag == 2 ? WmtState::PatchUndone : WmtState::PatchDone;
    case PatchDwnld: return ev.flag == 2 ? WmtState::PatchDone : ev.flag == 1 ? WmtState::PatchProgress : WmtState::PatchUndone;
    case FuncCtrl:
        if (!ev.hasStatus) return ev.flag ? WmtState::OnUndone : WmtState::OnDone;
        return ev.status == 0x404 ? WmtState::OnDone : ev.status == 0x420 ? WmtState::OnProgress : WmtState::OnUndone;
    }
    return WmtState::Invalid;
}

// Firmware name for a given chip, as Linux builds it (version is (fw_ver & 0xff) + 1).
inline int fwName(char *out, size_t cap, unsigned devId, uint32_t fwVer) {
    static const char hex[] = "0123456789abcdef";
    const char *pre = "mediatek/mt";
    size_t n = 0;
    auto put = [&](char c) { if (n + 1 < cap) out[n] = c; ++n; };
    auto puts = [&](const char *s) { while (*s) put(*s++); };
    auto put4 = [&](unsigned v) { for (int sh = 12; sh >= 0; sh -= 4) put(hex[(v >> sh) & 15]); };
    if (devId != 0x7925 && devId != 0x7922 && devId != 0x7961) return -1;
    puts(pre); put4(devId); puts("/BT_RAM_CODE_MT"); put4(devId); puts("_1_");
    unsigned v = (fwVer & 0xff) + 1;
    if (v >= 16) put(hex[v >> 4]);
    put(hex[v & 15]); puts("_hdr.bin");
    if (cap) out[n < cap ? n : cap - 1] = 0;
    return n < cap ? int(n) : -1;
}

// ---- download session ----------------------------------------------------------------
// Transport must do one WMT exchange: send the command and wait for the matching 0xe4 event
// (or fail). It also sleeps; the session only asks (sleepMs). Nothing is retried silently
// beyond the 20 PROGRESS polls the Linux loader allows.
template <class T>
struct Download {
    enum Step { Ok, ParseFail, SectionHeader, SectionData, BadEvent, Timeout, EnableFail, ResetFail } step = Ok;
    unsigned section = 0;
};

template <class T>
Download<T> downloadPatch(const Firmware &fw, T &t, unsigned devId) {
    Download<T> r;
    for (unsigned i = 0; i < fw.count; ++i) {
        const Section &s = fw.sec[i];
        r.section = i;
        if (s.dlSize == 0) continue;
        if (devId == 0x6639 && (s.dlMode & 0xff) != 1) continue;
        uint8_t hdr[1 + kDlHeader];
        hdr[0] = 0;
        for (unsigned k = 0; k < kDlHeader; ++k) hdr[1 + k] = s.header[k];
        bool undone = false;
        for (unsigned tries = 0;; ++tries) {
            WmtState st;
            if (!t.wmt(PatchDwnld, 0, hdr, sizeof hdr, st)) { r.step = Download<T>::SectionHeader; return r; }
            if (st == WmtState::PatchProgress) {
                if (tries >= 20) { r.step = Download<T>::Timeout; return r; }
                t.sleepMs(100); continue;
            }
            undone = st == WmtState::PatchUndone;
            break;
        }
        if (!undone) continue; // device already has this section
        const uint8_t *d = fw.bytes + s.offset;
        unsigned left = s.dlSize;
        for (unsigned pos = 0; left;) {
            unsigned n = left < kChunk ? left : kChunk;
            uint8_t flag = pos == 0 ? PktStart : n == left ? PktEnd : PktContinue;
            if (pos == 0 && n == left) flag = PktStart; // single chunk: Linux sends it as START
            WmtState st;
            if (!t.wmt(PatchDwnld, flag, d + pos, n, st)) { r.step = Download<T>::SectionData; return r; }
            pos += n; left -= n;
        }
    }
    t.sleepMs(120);
    r.step = Download<T>::Ok;
    return r;
}

// After the patch: write the reset option register, then WMT FUNC_CTRL(1) to turn BT on.
template <class T>
bool enableBluetooth(T &t) {
    if (!t.regWrite(kRegEpRstOpt, kEpRstInOutOpt)) return false;
    uint8_t on[1] = {1};
    WmtState st;
    if (!t.wmt(FuncCtrl, 0, on, sizeof on, st)) return false;
    return st == WmtState::OnDone;
}
} // namespace btmtk

namespace btmtk {
// ---- WMT over USB control transfers ----------------------------------------------------
// Linux btmtk (USB): the HCI command goes out as a class request to the interface
// (bmRequestType 0x20, bRequest 0, wIndex 0), and the WMT answer is polled with a vendor
// IN request (0xC0, bRequest 1, wValue 0x30, wIndex 0, wLength 64) until an 0xe4 event
// comes back. Register access: 0x63/0xC0 read (79xx), uhw write 0x02/0x5E, uhw read 0x01/0xDE.
constexpr uint8_t kReqHciCmdType = 0x20, kReqHciCmd = 0;
constexpr uint8_t kReqWmtEvtType = 0xC0, kReqWmtEvt = 1;
constexpr uint16_t kReqWmtEvtValue = 0x30, kReqWmtEvtLen = 64;
constexpr uint8_t kReqRegReadType = 0xC0;
constexpr uint8_t kReqUhwWriteType = 0x5E, kReqUhwWrite = 0x02;
constexpr uint8_t kReqUhwReadType = 0xDE, kReqUhwRead = 0x01;
constexpr unsigned kWmtTimeoutMs = 10000; // HCI_INIT_TIMEOUT

// Bus: bool ctrl(uint8_t type, uint8_t req, uint16_t value, uint16_t index, uint8_t *buf,
//                uint16_t len, uint16_t &actual);   void sleepMs(unsigned);
template <class Bus>
class UsbWmt {
public:
    explicit UsbWmt(Bus &b) : bus(b) {}
    unsigned polls = 0;      // event polls of the last exchange, for the log
    unsigned stale = 0;      // events dropped because the op did not match
    bool wmt(uint8_t op, uint8_t flag, const uint8_t *d, unsigned n, WmtState &st) {
        uint8_t cmd[kMaxWmtCmd + 3];
        unsigned len = buildWmt(cmd, sizeof cmd, op, flag, d, n);
        uint16_t actual = 0;
        if (!len || !bus.ctrl(kReqHciCmdType, kReqHciCmd, 0, 0, cmd, uint16_t(len), actual) || actual != len)
            return false;
        polls = 0;
        for (unsigned waited = 0; waited <= kWmtTimeoutMs; ++polls) {
            uint8_t ev[kReqWmtEvtLen];
            actual = 0;
            if (!bus.ctrl(kReqWmtEvtType, kReqWmtEvt, kReqWmtEvtValue, 0, ev, kReqWmtEvtLen, actual)) return false;
            WmtEvent we;
            if (actual && parseWmtEvent(ev, actual, we)) {
                if (we.op == op) { st = stateFor(op, we); return true; }
                ++stale;   // Linux fails with -EIO here; we do the same
                return false;
            }
            bus.sleepMs(1); ++waited;
        }
        return false;
    }
    bool regRead(uint32_t reg, uint32_t &val) {
        uint8_t b[4]; uint16_t actual = 0;
        if (!bus.ctrl(kReqRegReadType, kRegReadRequest, regValue(reg), regIndex(reg), b, 4, actual) || actual != 4) return false;
        val = le32(b); return true;
    }
    bool regWrite(uint32_t reg, uint32_t v) {
        uint8_t b[4] = {uint8_t(v), uint8_t(v >> 8), uint8_t(v >> 16), uint8_t(v >> 24)}; uint16_t actual = 0;
        return bus.ctrl(kReqUhwWriteType, kReqUhwWrite, regValue(reg), regIndex(reg), b, 4, actual) && actual == 4;
    }
    void sleepMs(unsigned ms) { bus.sleepMs(ms); }
private:
    Bus &bus;
};

// Chip identity as btmtk_usb_setup reads it.
struct ChipId { uint32_t chip, dev, fwVersion; bool flavor; };
template <class W>
bool readChipId(W &w, ChipId &id) {
    id = ChipId{};
    if (!w.regRead(kRegChipId, id.chip)) return false;
    if (id.chip == 0x7663) { id.dev = 0x7663; return true; }
    uint32_t fl = 0;
    if (!w.regRead(kRegDevId, id.dev) || !w.regRead(kRegFwVersion, id.fwVersion) || !w.regRead(kRegFwFlavor, fl))
        return false;
    id.dev &= 0xffff;
    id.flavor = (fl & 0x80) != 0;
    return true;
}

// Whole controller setup: identity, patch download, endpoint reset option, BT on.
enum class SetupStep { Ok, ChipId, WrongChip, Firmware, Download, Enable };
template <class W>
SetupStep setup(W &w, const uint8_t *fwBytes, size_t fwSize, ChipId &id, unsigned &failedSection) {
    failedSection = 0;
    if (!readChipId(w, id)) return SetupStep::ChipId;
    if (id.dev != 0x7925) return SetupStep::WrongChip;
    Firmware fw;
    if (!parseFirmware(fwBytes, fwSize, fw)) return SetupStep::Firmware;
    auto r = downloadPatch<W>(fw, w, id.dev);
    if (r.step != Download<W>::Ok) { failedSection = r.section; return SetupStep::Download; }
    return enableBluetooth(w) ? SetupStep::Ok : SetupStep::Enable;
}
} // namespace btmtk
