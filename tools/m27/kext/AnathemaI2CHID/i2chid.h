/* DesignWare I2C (Intel LPSS and AMD FCH) and HID-over-I2C framing. No kernel dependencies: test.cpp. */
#pragma once
#include <stdint.h>
#include <stddef.h>

enum {
    DW_CON = 0x00, DW_TAR = 0x04, DW_DATA_CMD = 0x10, DW_SS_HCNT = 0x14, DW_SS_LCNT = 0x18, DW_FS_HCNT = 0x1c,
    DW_FS_LCNT = 0x20, DW_INTR_MASK = 0x30, DW_CLR_INTR = 0x40, DW_ENABLE = 0x6c, DW_STATUS = 0x70, DW_TXFLR = 0x74,
    DW_RXFLR = 0x78, DW_SDA_HOLD = 0x7c, DW_TX_ABRT_SOURCE = 0x80, DW_ENABLE_STATUS = 0x9c, DW_COMP_PARAM = 0xf4, DW_COMP_TYPE = 0xfc,
};
#define DW_MAGIC 0x44570140u
enum { DW_CMD_READ = 0x100, DW_CMD_STOP = 0x200, DW_CMD_RESTART = 0x400 };

/* the bus timing the firmware gives (SSCN, FMCN) and the speed its devices want; 0: keep what is there */
struct DWTiming {
    uint16_t ss_hcnt, ss_lcnt, fs_hcnt, fs_lcnt;
    uint32_t sda_hold;
    int standard;                       /* a device on the bus is no faster than 100 kHz */
};

/* the controller's registers: the kext maps them, the test fakes them */
struct DWBus {
    uint32_t (*read)(void *, uint32_t);
    void (*write)(void *, uint32_t, uint32_t);
    void (*delay)(void *, uint32_t us);
    void *ctx;
    const DWTiming *timing;             /* none: fast mode with the firmware's counts */
};

static inline uint32_t dw_r(DWBus *b, uint32_t r) { return b->read(b->ctx, r); }
static inline void dw_w(DWBus *b, uint32_t r, uint32_t v) { b->write(b->ctx, r, v); }

static inline int dw_enable(DWBus *b, int on) {
    for (int i = 0; i < 500; i++) {
        dw_w(b, DW_ENABLE, (uint32_t)on);
        if ((int)(dw_r(b, DW_ENABLE_STATUS) & 1) == on) return 1;
        b->delay(b->ctx, 25);
    }
    return 0;
}

/* master, 7 bit, fast mode unless a device needs standard. Counts from the firmware's SSCN and FMCN (as OpenBSD's
 * dwiic_acpi takes them), else what the registers hold, else made up for a 100 to 133 MHz clock. */
static inline int dw_init(DWBus *b, uint8_t address) {
    const DWTiming *t = b->timing;
    int standard = t && t->standard;
    if (dw_r(b, DW_COMP_TYPE) != DW_MAGIC) return 0;
    if (!dw_enable(b, 0)) return 0;
    dw_w(b, DW_CON, standard ? 0x63 : 0x65);     /* master, standard or fast, restart, slave off */
    dw_w(b, DW_TAR, address);
    dw_w(b, DW_INTR_MASK, 0);
    if (t && t->ss_hcnt && t->ss_lcnt) { dw_w(b, DW_SS_HCNT, t->ss_hcnt); dw_w(b, DW_SS_LCNT, t->ss_lcnt); }
    else if (standard && !dw_r(b, DW_SS_HCNT)) { dw_w(b, DW_SS_HCNT, 0x214); dw_w(b, DW_SS_LCNT, 0x271); }
    if (t && t->fs_hcnt && t->fs_lcnt) { dw_w(b, DW_FS_HCNT, t->fs_hcnt); dw_w(b, DW_FS_LCNT, t->fs_lcnt); }
    else if (!dw_r(b, DW_FS_HCNT)) { dw_w(b, DW_FS_HCNT, 0x87); dw_w(b, DW_FS_LCNT, 0xf8); }
    if (t && t->sda_hold) dw_w(b, DW_SDA_HOLD, t->sda_hold);
    return dw_enable(b, 1);
}

/* writes wn bytes, then (after a repeated start) reads rn; either may be 0. 1 on success */
static inline int dw_transfer(DWBus *b, const uint8_t *w, size_t wn, uint8_t *r, size_t rn) {
    size_t total = wn + rn, sent = 0, got = 0;
    uint32_t param = dw_r(b, DW_COMP_PARAM);
    uint32_t tx_depth = ((param >> 16) & 0xff) + 1, rx_depth = ((param >> 8) & 0xff) + 1;
    if (!total) return 0;
    (void)dw_r(b, DW_CLR_INTR);
    for (int idle = 0; idle < 4000;) {
        int moved = 0;
        while (sent < total && dw_r(b, DW_TXFLR) < tx_depth) {
            uint32_t cmd;
            if (sent < wn) {
                cmd = w[sent];
            } else {
                if (sent - wn - got >= rx_depth) break;    /* the receive fifo must not overflow */
                cmd = DW_CMD_READ | (sent == wn && wn ? DW_CMD_RESTART : 0);
            }
            if (sent + 1 == total) cmd |= DW_CMD_STOP;
            dw_w(b, DW_DATA_CMD, cmd);
            sent++;
            moved = 1;
        }
        while (got < rn && dw_r(b, DW_RXFLR)) { r[got++] = (uint8_t)dw_r(b, DW_DATA_CMD); moved = 1; }
        if (dw_r(b, DW_TX_ABRT_SOURCE)) { (void)dw_r(b, DW_CLR_INTR); return 0; }    /* no acknowledge etc */
        if (sent == total && got == rn && !(dw_r(b, DW_STATUS) & 1)) return 1;
        if (moved) idle = 0;
        else { idle++; b->delay(b->ctx, 25); }
    }
    return 0;
}

struct I2CHIDDescriptor {
    uint16_t report_desc_length, report_desc_register, input_register, max_input_length;
    uint16_t output_register, command_register, data_register, vendor, product, version;
};

static inline uint16_t le16(const uint8_t *p) { return (uint16_t)(p[0] | p[1] << 8); }

static inline int hid_descriptor(const uint8_t d[30], I2CHIDDescriptor *h) {
    if (le16(d) != 30 || le16(d + 2) != 0x0100) return 0;
    h->report_desc_length = le16(d + 4);
    h->report_desc_register = le16(d + 6);
    h->input_register = le16(d + 8);
    h->max_input_length = le16(d + 10);
    h->output_register = le16(d + 12);
    h->command_register = le16(d + 16);
    h->data_register = le16(d + 18);
    h->vendor = le16(d + 20);
    h->product = le16(d + 22);
    h->version = le16(d + 24);
    return h->report_desc_length && h->max_input_length > 2;
}

/* an input read: 2 bytes of length (counting themselves), then the report. 0 when nothing is pending */
static inline size_t hid_input(const uint8_t *buf, size_t max) {
    if (max < 3) return 0;
    size_t n = le16(buf);
    return n > 2 && n <= max ? n - 2 : 0;
}

/* the 7 bit address in an I2cSerialBus descriptor of a _CRS buffer, 0 if there is none */
static inline uint8_t crs_i2c_address(const uint8_t *crs, size_t len) {
    for (size_t i = 0; i < len;) {
        uint8_t tag = crs[i];
        size_t size;
        if (tag & 0x80) {
            if (i + 3 > len) break;
            size = 3 + (size_t)le16(crs + i + 1);
        } else {
            size = 1 + (size_t)(tag & 7);
        }
        if (i + size > len || (tag >> 3) == 0x0f) break;
        if (tag == 0x8e && size >= 6 && crs[i + 5] == 1) {
            // ACPI I2cSerialBus: dw_init only supports 7-bit addressing.
            // Never mask a 10-bit address into a different device on this bus.
            if (size < 18 || (crs[i + 7] & 1)) return 0;
            size_t data = le16(crs + i + 10);
            if (data < 6 || data > size - 12) return 0;
            uint16_t address = le16(crs + i + 16);
            return address <= 0x7f ? (uint8_t)address : 0;
        }
        i += size;
    }
    return 0;
}

/* the base address of a Memory32Fixed descriptor (AMD's controllers), 0 if there is none */
static inline uint32_t crs_memory32(const uint8_t *crs, size_t len) {
    for (size_t i = 0; i < len;) {
        uint8_t tag = crs[i];
        size_t size = tag & 0x80 ? (i + 3 > len ? len : 3 + (size_t)le16(crs + i + 1)) : 1 + (size_t)(tag & 7);
        if (i + size > len || (tag >> 3) == 0x0f) break;
        if (tag == 0x86 && size >= 12) return (uint32_t)le16(crs + i + 4) | (uint32_t)le16(crs + i + 6) << 16;
        i += size;
    }
    return 0;
}

/* the connection speed of the first I2cSerialBus descriptor in Hz, 0 if there is none */
static inline uint32_t crs_i2c_speed(const uint8_t *crs, size_t len) {
    for (size_t i = 0; i < len;) {
        uint8_t tag = crs[i];
        size_t size = tag & 0x80 ? (i + 3 > len ? len : 3 + (size_t)le16(crs + i + 1)) : 1 + (size_t)(tag & 7);
        if (i + size > len || (tag >> 3) == 0x0f) break;
        if (tag == 0x8e && size >= 18 && crs[i + 5] == 1)
            return (uint32_t)le16(crs + i + 12) | (uint32_t)le16(crs + i + 14) << 16;
        i += size;
    }
    return 0;
}

/* GpioInt flags, as the descriptor has them: bit 0 edge (else level), bits 2:1 active high, low, both */
enum { GPIO_INT_EDGE = 1, GPIO_INT_POLARITY = 3 << 1, GPIO_INT_ACTIVE_LOW = 1 << 1, GPIO_INT_ACTIVE_BOTH = 2 << 1 };

/* the first GpioInt (a GPIO connection of interrupt type) of a _CRS buffer: its first pin, its flags and the path of
 * its controller, NUL-terminated in path[max]. 1 if there is one */
static inline int crs_gpio_int(const uint8_t *crs, size_t len, uint16_t *pin, uint16_t *flags, char *path,
                               size_t max) {
    for (size_t i = 0; i < len;) {
        uint8_t tag = crs[i];
        size_t size = tag & 0x80 ? (i + 3 > len ? len : 3 + (size_t)le16(crs + i + 1)) : 1 + (size_t)(tag & 7);
        if (i + size > len || (tag >> 3) == 0x0f) break;
        if (tag == 0x8c && size >= 23 && crs[i + 4] == 0) {
            const uint8_t *d = crs + i;
            size_t pins = le16(d + 14), name = le16(d + 17), vendor = le16(d + 19), end = vendor ? vendor : size;
            if (pins < 23 || pins + 2 > name || name >= end || end > size || !max) return 0;
            size_t n = 0;
            while (name + n < end && d[name + n] && n + 1 < max) { path[n] = (char)d[name + n]; n++; }
            if (!n || name + n >= end || d[name + n]) return 0;      /* empty, unterminated or too long */
            path[n] = 0;
            *pin = le16(d + pins);
            *flags = le16(d + 7);
            return 1;
        }
        i += size;
    }
    return 0;
}

struct HIDDispatchTrace {
    enum : unsigned { FirstAttempt = 1u, FirstSuccess = 2u };
    unsigned seen = 0;

    unsigned record(bool enabled, bool success) {
        if (!enabled) return 0;
        const unsigned now = FirstAttempt | (success ? FirstSuccess : 0u);
        const unsigned fresh = now & ~seen;
        seen |= now;
        return fresh;
    }
};

// UM5606WA ETPD on I2CC, GPIO 8. Leave the separate I2CA.TPL0
// touchscreen and other HID devices on their usual interrupt paths.
inline bool zenbook_pad(unsigned flag, unsigned want, const char *bus, const char *child, unsigned address, unsigned reg) {
    return flag == want && bus && child && address == 0x15 && reg == 1 &&
           !__builtin_strcmp(bus, "I2CC") && !__builtin_strcmp(child, "ETPD");
}
inline bool zenbook_poll_pad(unsigned flag, const char *bus, const char *child, unsigned address, unsigned reg) {
    return zenbook_pad(flag, 1, bus, child, address, reg);
}
// antouch=1: the ELAN9008 touchscreen, I2CA.TPL0 (ZenTouch.h); its address is read from _CRS, not required here.
// antouch=2: the same, read by polling and not by its GPIO interrupt (the pad's interrupt never came on this machine either)
// antouch=3: polled too, but read only while its interrupt pin is low (ScreenGate)
inline bool zenbook_touch(unsigned flag, const char *bus, const char *child) {
    return flag >= 1 && flag <= 3 && bus && child && !__builtin_strcmp(bus, "I2CA") && !__builtin_strcmp(child, "TPL0");
}
// anpadgesture=2: the same pad, its fingers given to Apple's multitouch stack (ZenTrackpad.h)
inline bool zenbook_mt_pad(unsigned flag, const char *bus, const char *child, unsigned address, unsigned reg) {
    return zenbook_pad(flag, 2, bus, child, address, reg);
}

/* When a polled touchscreen is read. HID over I2C says: when the device pulls its interrupt line low, and not before. antouch=2
 * read it 125 times a second regardless; on the laptop the screen then sent 9 reports of its first touch and never another.
 * Gated: only while the pin is low, with one blind read a second in case the pin means nothing here; three reports that came
 * with the pin high show that it does, and the gate opens for good. */
struct ScreenGate {
    enum : unsigned { kBlind = 125, kStray = 3 };
    bool gated = false;
    unsigned ticks = 0, low = 0, stray = 0, since = 0;

    bool read(bool pinLow) {
        ++ticks;
        if (pinLow) { ++low; since = 0; return true; }
        if (!gated) return true;
        if (++since < kBlind) return false;
        since = 0;
        return true;
    }
    bool report(bool pinLow) {              /* a report came; true: the gate was just given up */
        if (pinLow || !gated || ++stray < kStray) return false;
        gated = false;
        return true;
    }
};

/* How often a device without an interrupt is read, in ms. It may make reports faster than we read them, and keeps
 * those we are late for: one read per tick then runs ever further behind the finger. So each tick reads until the
 * device has nothing more (at most kReports, a broken one could answer for ever), and ticks come faster for a while
 * after a report. Only where `fast` is set, for the Zenbook's opted-in pad and screen: any other device is read as it always
 * was, once every 8 ms. */
struct PollPace {
    enum : unsigned { kIdleMs = 8, kActiveMs = 4, kHold = 12, kReports = 4 };
    bool fast = false;
    unsigned active = 0;

    unsigned reports() const { return fast ? (unsigned)kReports : 1; }
    unsigned next(bool input) {
        if (!fast) return kIdleMs;
        if (input) active = kHold;
        else if (active) active--;
        return active ? kActiveMs : kIdleMs;
    }
};

/* The next tick, counted from when this one was due and not from when its reads ended, so that their time does not
 * add to the period. A tick that is more than half a period late does not try to catch up. Any unit of time. */
static inline uint64_t next_tick(uint64_t due, uint64_t now, uint64_t period) {
    uint64_t next = due + period;
    return next < now + period / 2 ? now + period / 2 : next > now + period ? now + period : next;
}

/* For the log (ani2ctrace=1): how evenly a moving finger's reports come. A pause over 100 ms is a finger lifted. */
struct InputStats {
    enum : unsigned { kReports = 256, kPauseUs = 100000 };
    uint64_t last = 0, moving = 0;
    unsigned reports = 0, longest = 0, late = 0, burst = 0;

    bool record(uint64_t us, unsigned inTick) {     /* true: log the numbers, then clear() */
        uint64_t gap = last ? us - last : 0;
        last = us;
        if (inTick > burst) burst = inTick;
        if (!gap || gap > kPauseUs) return false;
        moving += gap;
        if (gap > longest) longest = (unsigned)gap;
        if (gap > 20000) late++;
        return ++reports >= kReports;
    }
    void clear() { moving = 0; reports = longest = late = burst = 0; }
};
