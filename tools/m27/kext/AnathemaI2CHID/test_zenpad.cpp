#include <cassert>
#include <cstdint>
#include <cstddef>
#include "ZenPad.h"
int main() {
    {   // the mouse-only descriptor: one application collection, report id 1, 8 + 24 data bits = convert's 4 bytes after the id
        const uint8_t *d = kZenMouseDescriptor; const size_t n = sizeof(kZenMouseDescriptor);
        int depth = 0, bits = 0, size = 0, count = 0; bool ok = true;
        for (size_t i = 0; i < n;) {
            const unsigned b = d[i], len = (b & 3) == 3 ? 4 : b & 3;
            if (i + 1 + len > n) { ok = false; break; }
            const unsigned tag = b & 0xfc;
            if (tag == 0xa0) ++depth; else if (tag == 0xc0) --depth;
            else if (tag == 0x74) size = d[i + 1];
            else if (tag == 0x94) count = d[i + 1];
            else if (tag == 0x80) bits += size * count;
            i += 1 + len;
        }
        assert(ok && depth == 0 && bits == 32 && d[6] == 0x85 && d[7] == 1);
    }
    ZenPad pad;
    uint8_t p[50] = {4, 3, 100, 0, 100}, mouse[5]{};
    p[28] = 1;
    auto sample = [&] { return pad.convert(p, sizeof(p), mouse); };
    assert(!sample());
    p[2] += 2; assert(!sample());
    ++p[2]; assert(sample() && mouse[2] == 1);
    p[28] = 2; p[6] = 0x13; p[7] = 50; p[9] = 100;
    assert(!sample());
    p[4] -= 60; p[9] -= 60;
    assert(sample() && mouse[4] == 1 && !mouse[2] && !mouse[3]);
    p[4] += 60; p[9] += 60;
    assert(sample() && mouse[4] == 255);
    p[6] = 3; assert(!sample()); // duplicate ID
    p[28] = 1; p[2] = 221; assert(!sample());
    p[29] = 1; assert(sample() && mouse[1] == 1);
    p[1] = 2; assert(sample() && !mouse[1]); // lost confidence
    p[1] = 3; p[29] = 0; p[3] = 255; assert(!sample());
    p[28] = 6; assert(!sample());
    for (unsigned i = 0; i < 50; ++i) assert(!pad.convert(p, i, mouse));
    p[28] = 1; p[3] = 0; p[2] = 10;
    p[26] = 0xf0; p[27] = 0xff;
    assert(!sample());
    p[26] = 0x20; p[27] = 0; p[2] += 5;
    assert(sample() && mouse[2] == 1); // rollover and two residual units
    p[27] = 5; p[2] = 210; p[29] = 1;
    assert(sample() && mouse[1] == 1 && !mouse[2]); // click survives gap
    ++p[2]; assert(!sample()); // discarded old residual
    p[2] += 2; assert(sample() && mouse[2] == 1);
    p[28] = 2; p[6] = 0x13;
    assert(!sample());
    p[27] = 10; p[4] -= 80; p[9] -= 80;
    assert(!sample()); // stale pair must not scroll
    p[4] += 60; p[9] += 60;
    assert(sample() && mouse[4] == 255);

    // the report of a release is lost: the button is let go once, with no movement
    assert(pad.pressed);                  // held since the click above
    assert(pad.expire(mouse) && mouse[0] == 1 && !mouse[1] && !mouse[2] && !mouse[3] && !mouse[4] && !pad.pressed);
    assert(!pad.expire(mouse));

    // spread: a report's movement goes out in parts that add up to it, the first at once
    ZenPad s;
    s.spread = 3; s.scale = 2;
    uint8_t q[50] = {4, 3, 100, 0, 100};
    q[28] = 1;
    uint16_t t = 0;
    auto at = [&](int x, int y) {
        q[2] = x & 255; q[3] = x >> 8; q[4] = y & 255; q[5] = y >> 8;
        t += 140; q[26] = t & 255; q[27] = t >> 8;
        return s.convert(q, sizeof(q), mouse);
    };
    int sx = 0, sy = 0;
    auto sum = [&] { sx += (int8_t)mouse[2]; sy += (int8_t)mouse[3]; };
    assert(!at(1000, 1000));
    assert(at(1018, 990)); sum();
    assert(sx == 3 && sy == -2);            // 9 and -5 counts, a third each, rounded away from zero
    assert(s.tick(mouse) && !mouse[1]); sum();
    assert(s.tick(mouse)); sum();
    assert(!s.tick(mouse) && sx == 9 && sy == -5);
    // the next report comes before the parts are out: nothing is lost
    sx = sy = 0;
    assert(at(1078, 990)); sum();
    assert(at(1138, 990)); sum();
    while (s.tick(mouse)) sum();
    assert(sx == 60 && !sy);
    // more than one report can hold is carried over, not dropped
    sx = sy = 0;
    assert(at(2138, 990)); sum();
    while (s.tick(mouse)) sum();
    assert(sx == 500);
    // a press sends what is left at once; a lift leaves nothing behind
    sx = sy = 0;
    assert(at(2198, 990)); sum();
    q[29] = 1; assert(at(2198, 990) && mouse[1] == 1); sum();
    assert(sx == 30 && !s.tick(mouse));
    q[29] = 0; assert(at(2198, 990));
    assert(at(2238, 990));
    q[1] = 0; at(2238, 990);
    assert(!s.tick(mouse) && !s.px);
    assert(s.scans > 0 && s.scanSum == 140 * s.scans && !s.scanLong && !s.scanSame);

    // tap and the right button
    ZenPad k;
    k.tap = true;
    uint8_t w[50] = {4, 3, 100, 0, 100, 0, 0x13, 200, 0, 100};
    uint16_t time = 0;
    auto frame = [&](int fingers, int dt, int press = 0) {
        w[28] = (uint8_t)fingers; w[29] = (uint8_t)press;
        time = (uint16_t)(time + dt); w[26] = time & 255; w[27] = time >> 8;
        return k.convert(w, sizeof(w), mouse);
    };
    // one finger, 80 ms: a left click, let go on the next tick
    assert(!frame(1, 100) && !frame(1, 800));
    assert(frame(0, 80) && mouse[1] == 1 && !mouse[2]);
    assert(k.tick(mouse) && !mouse[1] && !k.tick(mouse));
    // two fingers, lifted one after the other: a right click
    frame(1, 100); frame(2, 80); frame(1, 500);
    assert(frame(0, 80) && mouse[1] == 2);
    assert(k.tick(mouse) && !mouse[1]);
    // too long, or moved: no click
    frame(1, 100); frame(1, 1900); assert(!frame(0, 80));
    frame(1, 100); w[2] = 200; frame(1, 500); assert(!frame(0, 80) && !k.tick(mouse));
    w[2] = 100;
    // pressed with two fingers: the right button, held and released as one; no extra click at the lift
    frame(2, 100);
    assert(frame(2, 100, 1) && mouse[1] == 2);
    assert(frame(2, 100) && !mouse[1]);
    assert(!frame(0, 80));
    frame(1, 100);
    assert(frame(1, 100, 1) && mouse[1] == 1);
    // off unless asked for
    k = ZenPad{};
    time = 0;
    frame(1, 100); frame(1, 200); assert(!frame(0, 80) && !k.tick(mouse));
}
