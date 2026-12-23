#include <cassert>
#include <cstdint>
#include <cstddef>
#include <cstring>
#include <initializer_list>
#include "ZenTrackpad.h"

// A frame of the pad: report 4, contacts as {id, tip, confidence, x, y}, scan time in 100 us, count, button.
struct C { unsigned id; bool tip, conf; int x, y; };
static void pad(uint8_t p[50], std::initializer_list<C> contacts, unsigned scan, bool button = false) {
    memset(p, 0, 50);
    p[0] = 4;
    unsigned i = 0;
    for (const C &c : contacts) {
        uint8_t *f = p + 1 + 5 * i++;
        f[0] = (uint8_t)(c.id << 4 | (c.tip ? 2 : 0) | (c.conf ? 1 : 0));
        f[1] = (uint8_t)c.x; f[2] = (uint8_t)(c.x >> 8); f[3] = (uint8_t)c.y; f[4] = (uint8_t)(c.y >> 8);
    }
    p[26] = (uint8_t)scan; p[27] = (uint8_t)(scan >> 8);
    p[28] = (uint8_t)i;
    p[29] = button;
}
// what a finger of a frame says, read back the way the layout is written down
struct F { int x, y; unsigned type, state, major, minor, size, pressure, id, angle; };
static F finger(const uint8_t *r, unsigned i) {
    const uint8_t *p = r + ZenTrackpad::kHeader + ZenTrackpad::kFinger * i;
    uint32_t v = p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24;
    F f;
    f.x = (int)(v & 0x1fff); if (f.x & 0x1000) f.x -= 0x2000;
    f.y = (int)(v >> 13 & 0x1fff); if (f.y & 0x1000) f.y -= 0x2000;
    f.type = v >> 26 & 7; f.state = v >> 29;
    f.major = p[4]; f.minor = p[5]; f.size = p[6]; f.pressure = p[7];
    f.id = p[8] & 15; f.angle = p[8] >> 5;
    assert(!(p[8] & 16));
    return f;
}
static unsigned fingers(const ZenTrackpad::Reports &r, unsigned k) {
    assert(r.length[k] >= ZenTrackpad::kHeader && (r.length[k] - ZenTrackpad::kHeader) % ZenTrackpad::kFinger == 0);
    return (r.length[k] - ZenTrackpad::kHeader) / ZenTrackpad::kFinger;
}
static uint32_t stamp(const uint8_t *r) { assert((r[9] & 7) == 4); return (r[9] | r[10] << 8 | r[11] << 16) >> 3; }

int main() {
    // the geometry: both corners and the middle stay inside the 13 bits, and up is positive
    assert(ZenTrackpad::unitsX(0) == -3845 && ZenTrackpad::unitsX(4762) == 3846);
    assert(ZenTrackpad::unitsY(0) == 2503 && ZenTrackpad::unitsY(3099) == -2503);
    assert(ZenTrackpad::unitsX(2381) == 0 || ZenTrackpad::unitsX(2381) == 1);
    for (int v = 0; v <= 4762; ++v) assert(ZenTrackpad::unitsX(v) >= -4095 && ZenTrackpad::unitsX(v) <= 4095);
    // 0.0192 mm a count: the whole pad is 147.5 x 96 mm
    assert((ZenTrackpad::unitsX(4762) - ZenTrackpad::unitsX(0)) * 192 / 10000 == 147);

    ZenTrackpad t;
    ZenTrackpad::Reports r;
    uint8_t p[50];

    // nothing, and a pad with nobody on it, say nothing
    pad(p, {}, 100); t.convert(p, 50, r); assert(!r.count);

    // one finger down: starts, then moves
    pad(p, {{1, true, true, 2381, 1550}}, 1000);
    t.convert(p, 50, r);
    assert(r.count == 1 && fingers(r, 0) == 1 && r.length[0] == 21);
    assert(r.bytes[0][0] == 2 && r.bytes[0][1] == 0 && r.bytes[0][7] == 3 && r.bytes[0][8] == 0x31);
    assert(stamp(r.bytes[0]) == 90);        // the empty frame before started the clock at 100: 900 ticks
    F f = finger(r.bytes[0], 0);
    assert(f.state == 3 && f.id == 2 && f.type == 2 && f.angle == 4 && f.pressure == 5 && f.size == 10);
    assert(f.x >= 0 && f.x <= 1 && f.y >= -1 && f.y <= 1);
    pad(p, {{1, true, true, 2481, 1450}}, 1080);
    t.convert(p, 50, r);
    assert(r.count == 1); f = finger(r.bytes[0], 0);
    assert(f.state == 4 && f.x > 70 && f.y > 100 && stamp(r.bytes[0]) == 98);       // right and up are positive
    const int lastX = f.x, lastY = f.y;

    // the finger goes: leaving at the last place, then not touching, then an empty frame; the touch is over
    pad(p, {}, 1160);
    t.convert(p, 50, r);
    assert(r.count == 3 && fingers(r, 0) == 1 && fingers(r, 1) == 1 && fingers(r, 2) == 0);
    f = finger(r.bytes[0], 0); assert(f.state == 7 && f.x == lastX && f.y == lastY && f.pressure == 0 && f.size == 0);
    f = finger(r.bytes[1], 0); assert(f.state == 0 && f.major == 0 && f.id == 2);
    assert(r.bytes[2][7] == 2 && r.length[2] == 12);
    assert(stamp(r.bytes[1]) == stamp(r.bytes[0]) + 10 && stamp(r.bytes[2]) == stamp(r.bytes[0]) + 20);
    pad(p, {}, 1240); t.convert(p, 50, r); assert(!r.count);                         // and then it is quiet

    // two fingers, then three, then four, then five: one entry each, all in contact, in the order of their IDs
    pad(p, {{0, true, true, 1000, 1000}, {3, true, true, 2000, 1000}}, 2000);
    t.convert(p, 50, r);
    assert(r.count == 1 && fingers(r, 0) == 2 && finger(r.bytes[0], 0).state == 3 && finger(r.bytes[0], 1).state == 3);
    assert(finger(r.bytes[0], 0).id == 1 && finger(r.bytes[0], 1).id == 4);
    pad(p, {}, 2040); t.convert(p, 50, r); assert(r.count == 3);
    for (unsigned n = 1; n <= 5; ++n) {      // one more finger each frame: the new one starts, the others stay in contact
        C c[5]; for (unsigned i = 0; i < 5; ++i) c[i] = {i, true, true, (int)(500 + 700 * i), 1500};
        pad(p, {}, 2100 + 80 * n);
        p[28] = (uint8_t)n;
        for (unsigned i = 0; i < n; ++i) {
            uint8_t *q = p + 1 + 5 * i; q[0] = (uint8_t)(c[i].id << 4 | 3);
            q[1] = (uint8_t)c[i].x; q[2] = (uint8_t)(c[i].x >> 8); q[3] = (uint8_t)c[i].y; q[4] = (uint8_t)(c[i].y >> 8);
        }
        t.convert(p, 50, r);
        assert(r.count == 1 && fingers(r, 0) == n);
        for (unsigned i = 0; i < n; ++i) assert(finger(r.bytes[0], i).state == (i < n - 1 ? 4 : 3));
    }
    // five fingers, one of them leaves and another arrives: 6 entries at most, the leaving one says so
    pad(p, {{1, true, true, 1200, 1500}, {2, true, true, 1900, 1500}, {3, true, true, 2600, 1500},
            {4, true, true, 3300, 1500}, {5, true, true, 4000, 1500}}, 2500);
    t.convert(p, 50, r);
    assert(r.count == 1 && fingers(r, 0) == 6);                                   // 0 leaves, 1..5 stay: six entries
    unsigned stop = 0, active = 0, start = 0;
    for (unsigned i = 0; i < 6; ++i) { F g = finger(r.bytes[0], i); stop += g.state == 7; active += g.state == 4; start += g.state == 3; }
    assert(stop == 1 && active == 4 && start == 1);
    // all lift at once
    pad(p, {}, 2580); t.convert(p, 50, r);
    assert(r.count == 3 && fingers(r, 0) == 5 && fingers(r, 2) == 0);

    // a palm (touching, no confidence) is not a finger; a finger that turns into one is lifted
    t = ZenTrackpad{};
    pad(p, {{1, true, false, 2000, 2000}}, 100); t.convert(p, 50, r); assert(!r.count);
    pad(p, {{1, true, true, 2000, 2000}, {2, true, false, 2100, 2100}}, 180); t.convert(p, 50, r);
    assert(r.count == 1 && fingers(r, 0) == 1);
    pad(p, {{1, true, false, 2000, 2000}}, 260); t.convert(p, 50, r);
    assert(r.count == 3 && finger(r.bytes[0], 0).state == 7);
    // a slot that no longer touches is not a contact either
    pad(p, {{1, true, true, 2000, 2000}}, 340); t.convert(p, 50, r); assert(r.count == 1);
    pad(p, {{1, false, true, 2000, 2000}}, 420); t.convert(p, 50, r); assert(r.count == 3);

    // the click: with no finger down, and held under a finger (pressure goes up), and let go
    t = ZenTrackpad{};
    pad(p, {}, 100, true); t.convert(p, 50, r);
    assert(r.count == 1 && r.length[0] == 12 && r.bytes[0][1] == 1 && r.bytes[0][7] == 3);
    pad(p, {}, 180, true); t.convert(p, 50, r); assert(!r.count);
    pad(p, {{1, true, true, 2000, 2000}}, 260, true); t.convert(p, 50, r);
    assert(r.count == 1 && r.bytes[0][1] == 1 && finger(r.bytes[0], 0).pressure == 120);
    pad(p, {{1, true, true, 2000, 2000}}, 340, false); t.convert(p, 50, r);
    assert(r.count == 1 && r.bytes[0][1] == 0 && finger(r.bytes[0], 0).pressure == 5 && finger(r.bytes[0], 0).state == 4);
    pad(p, {}, 420); t.convert(p, 50, r); assert(r.count == 3);
    pad(p, {}, 500, true); t.convert(p, 50, r); assert(r.count == 1 && r.bytes[0][1] == 1);
    pad(p, {}, 580, false); t.convert(p, 50, r); assert(r.count == 1 && r.bytes[0][1] == 0 && r.bytes[0][7] == 2);

    // bad frames lift what was down and say nothing otherwise
    t = ZenTrackpad{};
    pad(p, {{1, true, true, 2000, 2000}}, 100); t.convert(p, 50, r); assert(r.count == 1);
    pad(p, {{1, true, true, 4763, 2000}}, 180); t.convert(p, 50, r); assert(r.count == 3);        // out of range
    pad(p, {{1, true, true, 2000, 2000}}, 260); t.convert(p, 50, r); assert(r.count == 1);
    pad(p, {{1, true, true, 2000, 2000}, {1, true, true, 2100, 2100}}, 340); t.convert(p, 50, r); assert(r.count == 3);
    pad(p, {{1, true, true, 2000, 2000}}, 420); t.convert(p, 50, r); assert(r.count == 1);
    pad(p, {{7, true, true, 2000, 2000}}, 500); t.convert(p, 50, r); assert(r.count == 3);        // ID out of range
    pad(p, {{1, true, true, 2000, 2000}}, 580); t.convert(p, 50, r); assert(r.count == 1);
    p[28] = 6; t.convert(p, 50, r); assert(r.count == 3);                                          // too many
    pad(p, {{1, true, true, 2000, 2000}}, 660); t.convert(p, 50, r); assert(r.count == 1);
    pad(p, {}, 740); t.convert(p, 49, r); assert(r.count == 3);                                    // short
    pad(p, {{1, true, true, 2000, 2000}}, 820); t.convert(p, 50, r); assert(r.count == 1);
    p[0] = 1; t.convert(p, 50, r); assert(r.count == 3);                                           // not report 4
    for (unsigned n = 0; n < 50; ++n) { t = ZenTrackpad{}; pad(p, {{1, true, true, 2000, 2000}}, 100); t.convert(p, n, r); assert(!r.count); }

    // a touch that lost its lift: after 200 ms the old one is ended and the finger starts again
    t = ZenTrackpad{};
    pad(p, {{1, true, true, 2000, 2000}}, 100); t.convert(p, 50, r);
    pad(p, {{1, true, true, 2100, 2000}}, 1100); t.convert(p, 50, r);                              // 100 ms: still the same
    assert(r.count == 1 && finger(r.bytes[0], 0).state == 4);
    pad(p, {{1, true, true, 4000, 100}}, 3200); t.convert(p, 50, r);                               // 210 ms: not bridged
    assert(r.count == 4 && finger(r.bytes[0], 0).state == 7 && finger(r.bytes[1], 0).state == 0 &&
           fingers(r, 2) == 0 && finger(r.bytes[3], 0).state == 3);

    // the clock: wraps at 16 bits, runs in milliseconds, and the 21 bits of the field wrap too
    t = ZenTrackpad{};
    pad(p, {{1, true, true, 2000, 2000}}, 0xfff0); t.convert(p, 50, r);
    pad(p, {{1, true, true, 2001, 2000}}, 0x0020); t.convert(p, 50, r);
    assert(stamp(r.bytes[0]) == 4);                                                                // 0x30 ticks = 4.8 ms
    t.ticks = 0x1fffff * 10 - 30; t.mask = 0;
    pad(p, {{1, true, true, 2000, 2000}}, 0x0040); t.convert(p, 50, r);
    assert(stamp(r.bytes[0]) == 0x1fffff);
    pad(p, {{1, true, true, 2002, 2000}}, 0x0040 + 200); t.convert(p, 50, r);
    assert(stamp(r.bytes[0]) == 19);                                                               // the field wraps: 21 bits

    // feature reports: the sizes the question gives are those of the answers; D9 is the pad's size; unknown ones are none
    uint8_t out[ZenTrackpad::kFeatureMax], q[5];
    const uint8_t ids[] = {0x00, 0x02, 0x7f, 0xa1, 0xc8, 0xd0, 0xd1, 0xd3, 0xd9};
    for (uint8_t id : ids) {
        size_t n = ZenTrackpad::feature(id, out);
        assert(n >= 2 && out[0] == id);
        ZenTrackpad::answer(id, q);
        assert(q[0] == 1 && q[1] == id && q[2] == 0 && q[3] == n - 1 && q[4] == 0);
    }
    assert(ZenTrackpad::feature(0x73, out) == 0 && ZenTrackpad::feature(0x31, out) == 0);
    ZenTrackpad::answer(0x73, q); assert(q[1] == 0x73 && q[3] == 0);
    assert(ZenTrackpad::feature(0xd9, out) == 17 && (out[1] | out[2] << 8) == 14750 && !out[3] && !out[4] &&
           (out[5] | out[6] << 8) == 9600 && !out[7] && !out[8]);
    assert(ZenTrackpad::feature(0xd1, out) == 2 && out[1] == 0x81);

    // the descriptor: well-formed items, reports 2 and 0x44, and the longest report is 1387 bytes + ID
    const uint8_t *d = ZenTrackpad::kDescriptor;
    const size_t dn = sizeof(ZenTrackpad::kDescriptor);
    int depth = 0, id = 0; unsigned size = 0, count = 0, report2 = 0, report44 = 0;
    for (size_t i = 0; i < dn;) {
        const uint8_t item = d[i], len = (item & 3) == 3 ? 4 : item & 3;
        assert(i + 1 + len <= dn);
        uint32_t v = 0; for (unsigned k = 0; k < len; ++k) v |= (uint32_t)d[i + 1 + k] << (8 * k);
        const unsigned tag = item >> 4 & 15, type = item >> 2 & 3;
        if (type == 1 && tag == 7) size = v;                    // report size
        if (type == 1 && tag == 9) count = v;                   // report count
        if (type == 1 && tag == 8) id = v;                      // report ID
        if (type == 0 && tag == 0xa) ++depth;
        if (type == 0 && item == 0xc0) --depth;
        if (type == 0 && tag == 8) { (id == 2 ? report2 : report44) += size * count; }
        i += 1 + len;
    }
    assert(depth == 0 && report2 == 3 + 5 + 16 + 32 && report44 == 8 * 1387 + 8 * 16);
    // so a report of up to 1 + 1387 bytes passes, and ours are shorter than that but longer than the mouse's 8
    assert(ZenTrackpad::kReportSize <= 1388 && ZenTrackpad::kReportSize > 8);
    assert(ZenTrackpad::kProduct == 0x340 && ZenTrackpad::kVendor == 0x5ac);

    // the surface report carries the sensor's rectangle, and DB holds the others behind their lengths
    uint8_t all[ZenTrackpad::kFeatureMax], one[ZenTrackpad::kFeatureMax], a[5];
    assert(ZenTrackpad::feature(0xd9, one) == 17 && (one[1] | one[2] << 8) == 14750 && (one[5] | one[6] << 8) == 9600);
    assert(ZenTrackpad::feature(0xdb, all) == 74 && all[0] == 0xdb && all[1] == 1 && all[2] == 2 && all[3] == 0 &&
           all[4] == 0xd1 && all[6] == 13 && all[8] == 0xd3 && all[50] == 0xd9 && all[67] == 5 && all[68] == 0 && all[69] == 0x7f);
    ZenTrackpad::answer(0xdb, a);
    assert(a[1] == 0xdb && a[3] == 0x4b);

    // a click held when the reports stop is let go once, finger and button
    ZenTrackpad s;
    pad(p, {{1, true, true, 2000, 1500}}, 100); p[29] = 1;
    s.convert(p, 50, r);
    assert(r.count == 1 && r.bytes[0][1] == 1 && s.pressed && s.mask);
    assert(s.expire(r) && r.count == 3 && !r.bytes[0][1] && finger(r.bytes[0], 0).state == 7 && !s.pressed && !s.mask);
    assert(!s.expire(r) && !r.count);
}
