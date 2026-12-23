#pragma once
// ASUF1209 precision report 4 -> the reports of an Apple trackpad, so that Apple's own multitouch stack (the
// AppleMultitouchDriver and AppleTopCase kexts, MultitouchSupport and hidd's multitouch filter, all of them in the 27
// image) makes the gestures: two-finger scroll and zoom, rotate, smart zoom, three- and four-finger swipes, five-finger
// pinch, tap to click, drag, secondary click. Nothing here makes a gesture; this only describes the fingers.
//
// What Apple's driver takes (read from its x86_64 slice in the 26C60 KDK, AppleTopCaseHIDEventDriver's
// handleInterruptReport and AppleMultitouchDevice's property decoding, not from anything else):
//   * an IOHIDDevice whose vendor and product ID match one of the trackpads in AppleTopCaseDriverV2's personalities
//     (here Apple 0x5ac, product 0x340: "Trackpad Intel MT2", built in) and whose primary usage is a mouse;
//   * input report 2 (the "simple mouse" report: ID, buttons, dx, dy, ...) of 8 bytes, whose byte 7 is the touch
//     state, and then from byte 8 the multitouch frame: a report ID 0x31, a 3-byte time stamp and 9 bytes for each
//     finger. The driver cuts the frame out of the report at byte 8 and parses it as report 0x31;
//   * feature report 1 as a question ("what is report N?": SET_REPORT {1, N}, then GET_REPORT 1 answers {1, N, status,
//     length lo, length hi}) and feature reports D1 (family), D3 (sensor rows, columns, packet size), D9 (size of the
//     surface in 0.01 mm), D0 and A1 (sensor regions), 7F (error counter), which it reads when it starts;
//   * a report descriptor with a report longer than any it sends (a frame is longer than the mouse report's 8 bytes,
//     and IOHIDFamily checks a report against the longest the descriptor declares).
// The layout of the finger packet and the meaning of its state bits are those of Apple's own Magic Trackpad 2 over
// USB (also documented by Linux's hid-magicmouse.c); the values of feature reports D0, A1, D3 and 7F are those a
// Magic Trackpad 2 gives, as VoodooInput's emulation of it does (THIRD_PARTY.md): their meaning is not known to us.
// Nothing of this has been run on a Mac or on the laptop.
struct ZenTrackpad {
    enum : unsigned { kPadFingers = 5, kFrameFingers = 6, kHeader = 12, kFinger = 9,
                      kReportSize = kHeader + kFinger * kFrameFingers, kMaxReports = 4, kFeatureMax = 80 };
    enum : uint8_t { kInactive = 0, kStart = 3, kActive = 4, kStop = 7 };    // near = 2, transition = 1, contact = 4
    // the pad: logical range of ASUF1209 and its size in 0.01 mm, from Windows' parse of its descriptor
    enum : int { kPadMaxX = 4762, kPadMaxY = 3099, kSurfaceW = 14750, kSurfaceH = 9600 };
    // the same, in the unit of the trackpad report (0.0192 mm: 8134 counts across a Magic Trackpad 2's 156 mm)
    enum : int { kUnitsX = 7691, kUnitsY = 5006, kLimit = 4095 };
    enum : uint16_t { kVendor = 0x5ac, kProduct = 0x340 };
    enum : uint32_t { kLongestGap = 2000 };                                  // 200 ms in 100 us ticks

    struct Reports {
        uint8_t bytes[kMaxReports][kReportSize];
        uint8_t length[kMaxReports];
        unsigned count;
    };

    uint16_t mask = 0;                  // the pad's contact IDs we have told Apple are down
    bool pressed = false, started = false;
    uint16_t lastScan = 0;
    uint32_t ticks = 0;                 // 100 us since the first frame
    int16_t lastX[16] = {}, lastY[16] = {};

    // ---- the report descriptor: a mouse (report 2) and a vendor input report of 1387 bytes (44) that only sets the
    // longest report; nothing is ever sent as 44
    static constexpr uint8_t kDescriptor[] = {
        0x05, 0x01, 0x09, 0x02, 0xa1, 0x01,                     // Generic Desktop, Mouse, Application
        0x85, 0x02,                                             //   Report ID 2
        0x09, 0x01, 0xa1, 0x00,                                 //   Pointer, Physical
        0x05, 0x09, 0x19, 0x01, 0x29, 0x03, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x03, 0x81, 0x02,   // 3 buttons
        0x75, 0x05, 0x95, 0x01, 0x81, 0x03,                     //     5 bits of padding
        0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x81, 0x25, 0x7f, 0x75, 0x08, 0x95, 0x02, 0x81, 0x06,   // X, Y
        0x75, 0x08, 0x95, 0x04, 0x81, 0x03,                     //     4 bytes: byte 7 is the touch state
        0xc0, 0xc0,
        0x05, 0x0d, 0x09, 0x05, 0xa1, 0x01,                     // Digitizer, Touch Pad, Application (never sent)
        0x06, 0x00, 0xff, 0x09, 0x0c, 0x15, 0x00, 0x26, 0xff, 0x00, 0x75, 0x08, 0x95, 0x10, 0x85, 0x3f, 0x81, 0x22,
        0xc0,
        0x06, 0x00, 0xff, 0x09, 0x0c, 0xa1, 0x01,               // vendor page, usage 0x0c, Application
        0x85, 0x44, 0x15, 0x00, 0x26, 0xff, 0x00, 0x75, 0x08, 0x96, 0x6b, 0x05, 0x81, 0x00,   //   Report ID 44, 1387 bytes
        0xc0,
    };

    // ---- feature reports: the answer to GET_REPORT id, with its ID first; 0 for one we do not have
    static size_t feature(uint8_t id, uint8_t *out) {      // out: kFeatureMax bytes
        static const uint8_t d3[] = {0xd3, 0x01, 0x16, 0x1e, 0x03, 0x95, 0x00, 0x14, 0x1e, 0x62, 0x05, 0x00, 0x00};
        static const uint8_t d0[] = {0xd0, 0x02, 0x01, 0x00, 0x14, 0x01, 0x00, 0x1e, 0x00, 0x02, 0x14, 0x02, 0x01,
                                     0x0e, 0x02, 0x00};
        static const uint8_t a1[] = {0xa1, 0x00, 0x00, 0x05, 0x00, 0xfc, 0x01};
        const uint8_t *src = nullptr;
        size_t n = 0;
        // the surface (width, height) and the sensor's rectangle on it, a Magic Trackpad 2's scaled to this pad
        static const uint8_t d9[17] = {0xd9, kSurfaceW & 0xff, kSurfaceW >> 8, 0, 0, kSurfaceH & 0xff, kSurfaceH >> 8,
                                       0, 0, 0xd5, 0xe4, 0x69, 0xff, 0x10, 0x1d, 0xd1, 0x21};
        switch (id) {
        case 0x00: { static const uint8_t v[] = {0x00, 0x01}; src = v; n = sizeof(v); break; }
        case 0x02: { static const uint8_t v[] = {0x02, 0x01}; src = v; n = sizeof(v); break; }
        case 0x7f: { static const uint8_t v[] = {0x7f, 0, 0, 0, 0}; src = v; n = sizeof(v); break; }
        case 0xc8: { static const uint8_t v[] = {0xc8, 0x08}; src = v; n = sizeof(v); break; }
        case 0xd0: src = d0; n = sizeof(d0); break;
        case 0xd1: { static const uint8_t v[] = {0xd1, 0x81}; src = v; n = sizeof(v); break; }
        case 0xd3: src = d3; n = sizeof(d3); break;
        case 0xa1: src = a1; n = sizeof(a1); break;
        case 0xd9: src = d9; n = sizeof(d9); break;
        case 0xdb: {    // several of the above in one, each behind its 2-byte LE length (including the last): asked first
            static const uint8_t list[] = {0xd1, 0xd3, 0xd0, 0xa1, 0xd9, 0x7f};
            size_t at = 0;
            out[at++] = 0xdb;
            out[at++] = 0x01;
            for (unsigned i = 0; i < sizeof(list); ++i) {
                uint8_t one[kFeatureMax];
                const size_t len = feature(list[i], one);
                out[at++] = (uint8_t)len; out[at++] = 0;
                for (size_t k = 0; k < len; ++k) out[at++] = one[k];
            }
            return at;
        }
        default: return 0;
        }
        for (size_t i = 0; i < n; ++i) out[i] = src[i];
        return n;
    }
    // GET_REPORT 1 after SET_REPORT {1, asked}: {1, asked, status, length of that report without its ID, as 16 bits}
    static size_t answer(uint8_t asked, uint8_t out[5]) {
        uint8_t scratch[kFeatureMax];
        const size_t n = feature(asked, scratch);
        out[0] = 1; out[1] = asked; out[2] = 0;
        // for DB the length Apple was seen to accept is one more than the bytes (VoodooInput's answer)
        out[3] = n ? (uint8_t)(asked == 0xdb ? n + 1 : n - 1) : 0; out[4] = 0;
        return 5;
    }

    // ---- fingers
    static int clamp(int v) { return v < -kLimit ? -kLimit : v > kLimit ? kLimit : v; }
    static int unitsX(int x) { return clamp(x * kUnitsX / kPadMaxX - kUnitsX / 2); }
    static int unitsY(int y) { return clamp(kUnitsY / 2 - y * kUnitsY / kPadMaxY); }

    struct Finger { uint8_t id, state; int16_t x, y; };

    // one frame: header (12 bytes) and the fingers; false if it does not fit
    static void frame(Reports &r, const Finger *f, unsigned nf, uint32_t ms, bool button, bool zero) {
        if (r.count >= kMaxReports) return;
        uint8_t *b = r.bytes[r.count];
        for (unsigned i = 0; i < kReportSize; ++i) b[i] = 0;
        b[0] = 2;                                           // the mouse report: no movement, the button, the state
        b[1] = button;
        b[7] = (nf || button) && !zero ? 3 : 2;
        b[8] = 0x31;
        const uint32_t t = (ms << 3) | 4;                   // 21 bits of milliseconds above a constant 100
        b[9] = (uint8_t)t; b[10] = (uint8_t)(t >> 8); b[11] = (uint8_t)(t >> 16);
        for (unsigned i = 0; i < nf; ++i) {
            uint8_t *p = b + kHeader + kFinger * i;
            const bool stop = f[i].state == kStop, gone = zero || f[i].state == kInactive;
            const uint32_t v = (uint32_t)(f[i].x & 0x1fff) | (uint32_t)(f[i].y & 0x1fff) << 13 |
                               (uint32_t)(f[i].id % 5 + 1) << 26 | (uint32_t)(zero ? kInactive : f[i].state) << 29;
            p[0] = (uint8_t)v; p[1] = (uint8_t)(v >> 8); p[2] = (uint8_t)(v >> 16); p[3] = (uint8_t)(v >> 24);
            if (!(stop || gone)) { p[4] = p[5] = 20; p[6] = 10; p[7] = button ? 120 : 5; }
            p[8] = (uint8_t)((f[i].id + 1) & 15) | (4 << 5);    // contact ID, and an angle of a quarter turn
        }
        r.length[r.count++] = (uint8_t)(kHeader + kFinger * nf);
    }

    // The frame of the pad turned into the frames of a trackpad, none if there is nothing to say. A finger that goes
    // is told once as leaving (7); when the last goes, as not touching (0), and then an empty frame ends the touch.
    // A bad frame, a palm (touching without confidence) and a gap in time all count as a lift: nothing bridges
    // contacts we cannot be sure are the same finger.
    void convert(const uint8_t *p, size_t n, Reports &out) {
        out.count = 0;
        uint16_t cur = 0;
        int x[16] = {}, y[16] = {};
        bool good = n == 50 && p[0] == 4 && p[28] <= kPadFingers;
        for (unsigned i = 0; good && i < p[28]; ++i) {
            const uint8_t *f = p + 1 + 5 * i;
            if (!(f[0] & 2)) continue;
            const unsigned id = f[0] >> 4;
            const int a = f[1] | (f[2] << 8), b = f[3] | (f[4] << 8);
            if (id > kPadFingers || (cur & (1u << id)) || a > kPadMaxX || b > kPadMaxY) { good = false; break; }
            cur |= (uint16_t)(1u << id);
            x[id] = unitsX(a);
            y[id] = unitsY(b);
            if (!(f[0] & 1)) cur &= (uint16_t)~(1u << id);       // a palm: seen, but not a finger
        }
        if (!good) cur = 0;
        const bool button = good && (p[29] & 1);
        uint32_t gap = 0;
        if (good) {
            const uint16_t scan = (uint16_t)(p[26] | (p[27] << 8));
            gap = started ? (uint16_t)(scan - lastScan) : 0;
            lastScan = scan;
            started = true;
            ticks += gap;
        }
        if (mask && gap > kLongestGap) {                         // the lift was lost: end that touch, begin this one
            lift(out, ticks / 10);
            mask = 0;
        }
        if (!cur && !mask && button == pressed) return;
        Finger f[kFrameFingers];
        unsigned nf = 0;
        const uint16_t leaving = (uint16_t)(mask & ~cur);
        for (unsigned id = 0; id < 16 && nf < kFrameFingers; ++id) {
            const uint16_t bit = (uint16_t)(1u << id);
            if (cur & bit) {
                f[nf++] = {(uint8_t)id, (uint8_t)(mask & bit ? kActive : kStart), (int16_t)x[id], (int16_t)y[id]};
                lastX[id] = (int16_t)x[id];
                lastY[id] = (int16_t)y[id];
            } else if (leaving & bit) {
                f[nf++] = {(uint8_t)id, kStop, lastX[id], lastY[id]};
            }
        }
        const uint32_t ms = ticks / 10;
        frame(out, f, nf, ms, button, false);
        if (!cur && leaving) {
            for (unsigned i = 0; i < nf; ++i) f[i].state = kInactive;
            frame(out, f, nf, ms + 10, button, true);
            frame(out, f, 0, ms + 20, button, false);
        }
        pressed = button;
        mask = cur;
    }

    // the reports stopped with a finger or the button down: their release was lost. Ends the touch; false if none was
    enum : unsigned { kSilentMs = 500 };
    bool expire(Reports &out) {
        out.count = 0;
        if (!mask && !pressed) return false;
        lift(out, ticks / 10);
        mask = 0;
        return true;
    }

    // everything that is down goes up, at ms
    void lift(Reports &out, uint32_t ms) {
        Finger f[kFrameFingers];
        unsigned nf = 0;
        for (unsigned id = 0; id < 16 && nf < kFrameFingers; ++id)
            if (mask & (1u << id)) f[nf++] = {(uint8_t)id, kStop, lastX[id], lastY[id]};
        frame(out, f, nf, ms, false, false);
        for (unsigned i = 0; i < nf; ++i) f[i].state = kInactive;
        frame(out, f, nf, ms + 10, false, true);
        frame(out, f, 0, ms + 20, false, false);
        pressed = false;
    }
};
