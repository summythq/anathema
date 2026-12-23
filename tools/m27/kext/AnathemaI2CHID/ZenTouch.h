#pragma once
#include <stdint.h>
#include <stddef.h>
// ELAN9008 (I2CA.TPL0, the Zenbook S16's touchscreen) report 1 -> an absolute pointer, as a tablet gives it.
// macOS has no touchscreen input of its own: raw digitizer reports reach IOHIDEventDriver and nothing uses them (as with
// the precision pad, PLATFORM.md). So one finger is a pointer that is where the finger is, with the left button while it
// touches (a tap is a click, a drag is a drag), and two or more fingers scroll. Not run on the laptop.
//
// Report 1 (61 bytes with the ID), read back from Windows' parse of the descriptor by filling a report through
// HidP_SetUsageValue and seeing which bytes it changed: five contacts of 11 bytes from byte 1, each
//   +0 bit 0 tip switch, bits 2..7 contact ID   +1 width  +2 height   +3,+4 X (16 bits)   +7,+8 Y (16 bits)
// (+5, +6 and +9, +10 are in no usage), then at 56..59 the scan time (32 bits, 100 us) and at 60 the contact count.
// X is 0..3984 and Y 0..2256 over 344 x 215 mm. No confidence usage: every contact is one.
struct ZenTouch {
    enum : int { kLength = 61, kFingers = 5, kStride = 11, kMaxX = 3984, kMaxY = 2256, kAbs = 32767 };
    enum : int { kPerTick = 60 };               // 5 mm of two-finger travel (11.6 units a mm) for a wheel tick
    enum : uint32_t { kLongestGap = 1000 };      // 100 ms in 100 us ticks
    enum : int { kSlop = 29 };                   // 2.5 mm: a finger that stays this close to where it landed is a tap, not a drag
    enum : unsigned { kSilentMs = 200 };         // no report for this long: the finger is gone (expire)

    static constexpr uint8_t kDescriptor[] = {
        0x05, 0x01, 0x09, 0x02, 0xa1, 0x01,                     // Generic Desktop, Mouse, Application
        0x85, 0x01, 0x09, 0x01, 0xa1, 0x00,                     //   Report ID 1, Pointer, Physical
        0x05, 0x09, 0x19, 0x01, 0x29, 0x03, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x03, 0x81, 0x02,   // 3 buttons
        0x75, 0x05, 0x95, 0x01, 0x81, 0x03,                     //     5 bits of padding
        0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x00, 0x26, 0xff, 0x7f, 0x75, 0x10, 0x95, 0x02, 0x81, 0x02, // X, Y absolute
        0x09, 0x38, 0x15, 0x81, 0x25, 0x7f, 0x75, 0x08, 0x95, 0x01, 0x81, 0x06,   // wheel
        0x05, 0x0c, 0x0a, 0x38, 0x02, 0x95, 0x01, 0x81, 0x06,   // AC Pan
        0xc0, 0xc0,
    };
    enum : unsigned { kReport = 8 };

    struct Reports { uint8_t bytes[3][kReport]; unsigned count; };

    uint16_t mask = 0;                  // contact IDs down
    bool left = false, scrolling = false, started = false;
    int px = 0, py = 0;                 // where the pointer is, 0..kAbs
    int ax = 0, ay = 0;                 // the finger-pair's centre, in pad units, when scrolling
    int rx = 0, ry = 0;
    uint16_t lastScan = 0;
    int downX = 0, downY = 0;           // where the one finger landed, in pad units
    bool dragging = false;

    static int absX(int x) { return x * kAbs / kMaxX; }
    static int absY(int y) { return y * kAbs / kMaxY; }
    static int tick(int delta, int &residual) {
        const int total = residual + delta;
        const int v = total / kPerTick;
        residual = total % kPerTick;
        return v < -127 ? -127 : v > 127 ? 127 : v;
    }
    void put(Reports &r, bool button, int wheel, int pan) {
        uint8_t *b = r.bytes[r.count++];
        b[0] = 1; b[1] = button;
        b[2] = (uint8_t)px; b[3] = (uint8_t)(px >> 8); b[4] = (uint8_t)py; b[5] = (uint8_t)(py >> 8);
        b[6] = (uint8_t)wheel; b[7] = (uint8_t)pan;
        left = button;
    }

    // The screen reports for as long as a finger touches, so silence means it has left, even when the report that said so was
    // lost (a failed read). Without this the left button stayed down for ever, and a button held by one device blocks the
    // clicks of every other. Linux's hid-multitouch does the same after 100 ms; our reads can come 60 ms apart.
    bool expire(Reports &out) {
        out.count = 0;
        if (!mask && !left) return false;
        mask = 0; scrolling = false; rx = ry = 0;
        if (left) put(out, false, 0, 0);
        return true;
    }

    // one finger: the pointer stays where the finger landed until it has clearly moved, else the wobble of a tap drags
    void follow(int x, int y, bool landed) {
        if (landed) { downX = x; downY = y; dragging = false; }
        const int dx = x - downX, dy = y - downY;
        if (dx > kSlop || dx < -kSlop || dy > kSlop || dy < -kSlop) dragging = true;
        if (landed || dragging) { px = absX(x); py = absY(y); }
    }

    void convert(const uint8_t *p, size_t n, Reports &out) {
        out.count = 0;
        uint16_t cur = 0;
        int x[16] = {}, y[16] = {};
        bool good = n == kLength && p[0] == 1 && p[60] <= kFingers;
        unsigned active = 0;
        for (unsigned i = 0; good && i < p[60]; ++i) {
            const uint8_t *f = p + 1 + kStride * i;
            if (!(f[0] & 1)) continue;
            const unsigned id = f[0] >> 2;
            const int a = f[3] | (f[4] << 8), b = f[7] | (f[8] << 8);
            if ((cur & (1u << (id & 15))) || id > 15 || a > kMaxX || b > kMaxY) { good = false; break; }
            cur |= (uint16_t)(1u << id);
            x[id] = a; y[id] = b;
            ++active;
        }
        if (!good) { cur = 0; active = 0; }
        uint32_t gap = 0;
        if (good) {
            const uint16_t scan = (uint16_t)(p[56] | (p[57] << 8));         // 16 bits of the 32 are enough for a gap
            gap = started ? (uint16_t)(scan - lastScan) : 0;
            lastScan = scan;
            started = true;
        }
        if (!cur) {                                      // nobody touches: let go, once
            const bool was = mask || left;
            mask = 0; scrolling = false; rx = ry = 0;
            if (was && left) put(out, false, 0, 0);
            return;
        }
        // the centre and the IDs of the fingers
        int sx = 0, sy = 0;
        for (unsigned id = 0; id < 16; ++id) if (cur & (1u << id)) { sx += x[id]; sy += y[id]; }
        sx /= (int)active; sy /= (int)active;
        const bool same = cur == mask && gap <= kLongestGap;
        if (active >= 2) {
            if (!scrolling || !same) {                   // a second finger: the button comes up, the scroll starts here
                if (left) put(out, false, 0, 0);
                scrolling = true;
                rx = ry = 0;
            } else {
                const int wheel = tick(ay - sy, ry), pan = tick(ax - sx, rx);   // fingers up: the page goes down
                if (wheel || pan) put(out, false, wheel, pan);
            }
            ax = sx; ay = sy;
        } else if (!scrolling) {                         // one finger, and no scroll since the last time none touched
            unsigned id = 0;
            while (!(cur & (1u << id))) ++id;
            follow(x[id], y[id], cur != mask);
            if (!mask) {                                 // arrives: the pointer goes there, then the button goes down
                put(out, false, 0, 0);
                put(out, true, 0, 0);
            } else if (same || cur == mask) {
                put(out, true, 0, 0);                    // moves with the button down: a drag
            } else {                                     // another finger in place of the first: a new touch
                put(out, false, 0, 0);
                put(out, true, 0, 0);
            }
        }
        mask = cur;
    }
};
