#pragma once
// ASUF1209 precision report 4 -> existing 5-byte relative mouse report 1.
// Scale with residuals so slow moves accumulate. Never bridge contact changes.
// anpadmouse=1 with anpadgesture=1: the device presents only this descriptor (Report ID 1, three buttons, relative X, Y and wheel:
// the 5 bytes ZenPad::convert makes). The pad's own descriptor also holds a touchpad digitizer, and Apple's IOHIDEventDriver then
// logs "report not present in digitizer collection" for every mouse report it is given.
static constexpr uint8_t kZenMouseDescriptor[] = {
    0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x85, 0x01, 0x09, 0x01, 0xa1, 0x00,
    0x05, 0x09, 0x19, 0x01, 0x29, 0x03, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x03, 0x81, 0x02,
    0x75, 0x05, 0x95, 0x01, 0x81, 0x03,
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x09, 0x38, 0x15, 0x81, 0x25, 0x7f, 0x75, 0x08, 0x95, 0x03, 0x81, 0x06,
    0xc0, 0xc0,
};
struct ZenPad {
    unsigned ids = 0;
    uint16_t lastScan = 0;
    int x = 0, y = 0, rx = 0, ry = 0;
    bool pressed = false;
    // The pad's reports come about 14 ms apart, often later, on a 120 Hz screen: moved whole, the pointer steps. With
    // spread > 1 a report's movement goes out in that many parts, the first at once and the rest from tick() (every 4 ms).
    int scale = 3;              // pad units (about 33 per mm) per count of one finger's movement
    unsigned spread = 1;
    // The mouse's other actions. A press with two fingers down is the right button. tap: a short touch that does not move
    // and is not pressed clicks when it lifts, with one finger left, with two right.
    bool tap = false;
    uint8_t button = 1;         // which button the press in progress is
    bool releaseTap = false;    // a tap's button is down: the next report or tick lets it go
    unsigned touchTime = 0, touchMoved = 0, touchFingers = 0;
    bool touchPressed = false;
    enum : unsigned { kTapTime = 1800, kTapMove = 60 };   // 180 ms in Scan Time's unit; about 2 mm in pad units
    int px = 0, py = 0;         // movement not yet sent
    unsigned left = 0;          // parts still to send
    // what the pad says about itself (Scan Time, 100 us): its own report interval, to set beside the one we see
    unsigned scans = 0, scanSum = 0, scanLong = 0, scanSame = 0;
    // no report for this long with the button down: the report of its release was lost
    enum : unsigned { kSilentMs = 500 };
    bool expire(uint8_t out[5]) {
        if (!pressed) return false;
        pressed = false; ids = 0; rx = ry = 0; px = py = 0; left = 0; releaseTap = false; button = 1;
        out[0] = 1; out[1] = out[2] = out[3] = out[4] = 0;
        return true;
    }
    static int step(int delta, int &residual, int scale) {
        int total = residual + delta;
        int value = total / scale;
        residual = total % scale;
        return value;
    }
    static int clamp(int v) { return v < -127 ? -127 : v > 127 ? 127 : v; }
    // one of n parts of v, rounded away from zero so that small movements are not held back
    static int part(int v, unsigned n) { return (v + (v > 0 ? (int)n - 1 : v < 0 ? 1 - (int)n : 0)) / (int)n; }
    void take(uint8_t out[5]) {
        const int dx = clamp(part(px, left ? left : 1)), dy = clamp(part(py, left ? left : 1));
        px -= dx; py -= dy;
        out[2] = (uint8_t)dx; out[3] = (uint8_t)dy;
        if (left) left--;
        if (!left && (px || py)) left = 1;      // more than a report holds: the rest follows
    }
    // a tick with no report from the pad: the next part of the last movement
    bool tick(uint8_t out[5]) {
        if (releaseTap) {
            releaseTap = false;
            out[0] = 1; out[1] = out[2] = out[3] = out[4] = 0;
            return true;
        }
        if (!px && !py) return false;
        out[0] = 1; out[1] = pressed ? button : 0; out[4] = 0;
        take(out);
        return true;
    }
    bool convert(const uint8_t *p, size_t n, uint8_t out[5]) {
        unsigned mask = 0, active = 0;
        int sx = 0, sy = 0;
        bool good = n == 50 && p[0] == 4 && p[28] <= 5;
        for (unsigned i = 0; good && i < p[28]; ++i) {
            const uint8_t *f = p + 1 + 5*i;
            if (!(f[0] & 2)) continue;
            unsigned id = f[0] >> 4;
            int a = f[1] | (f[2] << 8), b = f[3] | (f[4] << 8);
            if (!(f[0] & 1) || id > 5 || (mask & (1u << id)) ||
                a > 4762 || b > 3099 || ++active > 2) { good = false; break; }
            mask |= 1u << id;
            sx += a;
            sy += b;
        }
        if (!good) mask = 0;
        bool click = good && (p[29] & 1);
        bool change = click != pressed;
        pressed = click;
        if (click && change) button = active >= 2 ? 2 : 1;
        if (releaseTap) { releaseTap = false; change = true; }
        out[0] = 1; out[1] = click ? button : 0; out[2] = out[3] = out[4] = 0;
        // A lost lift can leave the same contact ID at a distant position.
        // HID Scan Time uses 100 us ticks and wraps at 16 bits. Re-anchor
        // after a gap over 100 ms, preserving ordinary timestamp rollover.
        const uint16_t scan = good ? (uint16_t)(p[26] | (p[27] << 8)) : 0;
        const uint16_t elapsed = (uint16_t)(scan - lastScan);
        lastScan = scan;
        if (good && mask && mask == ids && elapsed <= 1000) {
            scans++; scanSum += elapsed;
            if (elapsed > 200) scanLong++;
            if (!elapsed) scanSame++;
        }
        // a tap: a touch from the first finger to the last, short, still, not pressed
        if (mask && !ids) { touchTime = touchMoved = touchFingers = 0; touchPressed = false; }
        else if (ids) touchTime += elapsed;
        if (mask && mask == ids) {
            const unsigned far = (unsigned)((sx > x ? sx - x : x - sx) + (sy > y ? sy - y : y - sy));
            touchMoved += far / (active ? active : 1);
        }
        if (active > touchFingers) touchFingers = active;
        if (click) touchPressed = true;
        const bool tapped = tap && good && !mask && ids && !touchPressed && touchTime <= kTapTime && touchMoved <= kTapMove;
        bool moved = false;
        if (!mask || mask != ids || elapsed > 1000) {
            rx = ry = 0;
        } else if (active == 1) {
            const int dx = step(sx - x, rx, scale), dy = step(sy - y, ry, scale);
            px += dx; py += dy;
            moved = dx || dy;
        } else {
            // Sum of two coordinates, 60 units per finger per wheel tick.
            out[4] = (uint8_t)clamp(step(y - sy, ry, 120));
        }
        ids = mask; x = sx; y = sy;
        // a lift, a new finger or the button: what is still to go goes now, so a click lands where the pointer was going
        if (!mask || change) left = 1;
        else if (moved) left = spread;
        if (px || py) take(out);
        if (!mask) { px = py = 0; left = 0; }
        if (tapped) {
            out[1] = touchFingers >= 2 ? 2 : 1;
            releaseTap = true;
            return true;
        }
        return change || out[2] || out[3] || out[4];
    }
};
