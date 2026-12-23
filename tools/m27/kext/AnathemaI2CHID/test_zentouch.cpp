#include <cassert>
#include <cstdint>
#include <cstddef>
#include <cstring>
#include <initializer_list>
#include "ZenTouch.h"

// A report 1 as the screen gives it: contacts {id, x, y}, scan time in 100 us. Lifted contacts are tip-off entries.
struct T { unsigned id; bool tip; int x, y; };
static void shot(uint8_t p[61], std::initializer_list<T> c, unsigned scan) {
    memset(p, 0, 61);
    p[0] = 1;
    unsigned i = 0;
    for (const T &t : c) {
        uint8_t *f = p + 1 + 11 * i++;
        f[0] = (uint8_t)(t.id << 2 | (t.tip ? 1 : 0));
        f[1] = 20; f[2] = 20;
        f[3] = (uint8_t)t.x; f[4] = (uint8_t)(t.x >> 8); f[7] = (uint8_t)t.y; f[8] = (uint8_t)(t.y >> 8);
    }
    p[56] = (uint8_t)scan; p[57] = (uint8_t)(scan >> 8); p[58] = (uint8_t)(scan >> 16); p[59] = (uint8_t)(scan >> 24);
    p[60] = (uint8_t)i;
}
struct R { unsigned buttons; int x, y, wheel, pan; };
static R rep(const ZenTouch::Reports &r, unsigned i) {
    const uint8_t *b = r.bytes[i];
    assert(b[0] == 1);
    return {b[1], b[2] | b[3] << 8, b[4] | b[5] << 8, (int8_t)b[6], (int8_t)b[7]};
}
static ZenTouch::Reports go(ZenTouch &z, std::initializer_list<T> c, unsigned scan) {
    uint8_t p[61]; shot(p, c, scan);
    ZenTouch::Reports r; z.convert(p, 61, r);
    return r;
}

int main() {
    // geometry: corners map to the ends of the absolute range
    assert(ZenTouch::absX(0) == 0 && ZenTouch::absX(ZenTouch::kMaxX) == ZenTouch::kAbs);
    assert(ZenTouch::absY(0) == 0 && ZenTouch::absY(ZenTouch::kMaxY) == ZenTouch::kAbs);

    {   // tap: the pointer goes there, the button goes down, the button comes up; nothing when nothing touches
        ZenTouch z;
        auto r = go(z, {{0, true, 1992, 1128}}, 100);
        assert(r.count == 2);
        R a = rep(r, 0), b = rep(r, 1);
        assert(a.buttons == 0 && b.buttons == 1 && a.x == ZenTouch::kAbs / 2 && b.x == a.x && a.y == b.y);
        r = go(z, {{0, true, 1992, 1128}}, 180);
        assert(r.count == 1 && rep(r, 0).buttons == 1);                     // still down, same place
        r = go(z, {{0, false, 1992, 1128}}, 260);
        assert(r.count == 1 && rep(r, 0).buttons == 0 && rep(r, 0).x == a.x);
        r = go(z, {}, 340);
        assert(r.count == 0);
    }
    {   // drag: the position follows the finger with the button down
        ZenTouch z;
        go(z, {{3, true, 400, 400}}, 10);
        auto r = go(z, {{3, true, 1200, 900}}, 60);
        assert(r.count == 1 && rep(r, 0).buttons == 1 && rep(r, 0).x == ZenTouch::absX(1200) && rep(r, 0).y == ZenTouch::absY(900));
        r = go(z, {}, 90);
        assert(r.count == 1 && rep(r, 0).buttons == 0);
    }
    {   // two fingers: the button comes up (it was down for the first), then they scroll, fingers up = wheel down
        ZenTouch z;
        go(z, {{0, true, 1000, 1000}}, 10);
        auto r = go(z, {{0, true, 1000, 1000}, {1, true, 1100, 1000}}, 30);
        assert(r.count == 1 && rep(r, 0).buttons == 0);                     // let go once
        r = go(z, {{0, true, 1000, 880}, {1, true, 1100, 880}}, 50);       // both up by 120 units: 2 ticks
        assert(r.count == 1 && rep(r, 0).wheel == 2 && rep(r, 0).pan == 0 && rep(r, 0).buttons == 0);
        r = go(z, {{0, true, 1000, 880}, {1, true, 1100, 880}}, 70);       // not moving: nothing
        assert(r.count == 0);
        r = go(z, {{0, true, 1030, 880}, {1, true, 1130, 880}}, 90);        // right by 30: half a tick, kept
        assert(r.count == 0);
        r = go(z, {{0, true, 1060, 880}, {1, true, 1160, 880}}, 110);       // and 30 more: one tick of pan
        assert(r.count == 1 && rep(r, 0).pan == -1);
        // one finger lifts: still two-finger mode until nobody touches, no stray click
        r = go(z, {{0, true, 1060, 880}, {1, false, 1160, 880}}, 130);
        assert(r.count == 0);
        r = go(z, {}, 150);
        assert(r.count == 0);
        r = go(z, {{0, true, 500, 500}}, 170);                              // a new touch clicks again
        assert(r.count == 2 && rep(r, 1).buttons == 1);
    }
    {   // the lift report is lost: the button must not stay down
        ZenTouch z;
        ZenTouch::Reports r;
        assert(!z.expire(r) && r.count == 0);                               // nothing down, nothing to end
        go(z, {{0, true, 800, 800}}, 10);
        assert(z.left);
        assert(z.expire(r) && r.count == 1 && rep(r, 0).buttons == 0 && rep(r, 0).x == ZenTouch::absX(800) && !z.left);
        assert(!z.expire(r) && r.count == 0);                               // once
        r = go(z, {{0, true, 2000, 900}}, 9000);                            // the next touch is a new click, not a drag there
        assert(r.count == 2 && rep(r, 0).buttons == 0 && rep(r, 1).buttons == 1 && rep(r, 0).x == ZenTouch::absX(2000));
        go(z, {{0, true, 800, 800}, {1, true, 900, 800}}, 9100);            // a scroll that ends in silence starts afresh too
        assert(!z.left && z.expire(r) && r.count == 0);
        r = go(z, {{0, true, 500, 500}}, 12000);
        assert(r.count == 2 && rep(r, 1).buttons == 1);
    }
    {   // a tap that wobbles is a click in one place; past the slop the pointer follows, and keeps following on the way back
        ZenTouch z;
        go(z, {{0, true, 800, 800}}, 10);
        auto r = go(z, {{0, true, 800 + ZenTouch::kSlop, 800 - ZenTouch::kSlop}}, 90);
        assert(r.count == 1 && rep(r, 0).buttons == 1 && rep(r, 0).x == ZenTouch::absX(800) && rep(r, 0).y == ZenTouch::absY(800));
        r = go(z, {{0, true, 801 + ZenTouch::kSlop, 800}}, 170);
        assert(rep(r, 0).x == ZenTouch::absX(801 + ZenTouch::kSlop));
        r = go(z, {{0, true, 801, 800}}, 250);
        assert(rep(r, 0).x == ZenTouch::absX(801));
    }
    {   // a gap of more than 100 ms restarts the scroll rather than jumping
        ZenTouch z;
        go(z, {{0, true, 1000, 1000}, {1, true, 1100, 1000}}, 10);
        go(z, {{0, true, 1000, 1000}, {1, true, 1100, 1000}}, 40);
        auto r = go(z, {{0, true, 1000, 100}, {1, true, 1100, 100}}, 40 + ZenTouch::kLongestGap + 5);
        assert(r.count == 0);
    }
    {   // bad reports let go and are not believed: wrong length, id, count, duplicate contact, coordinates out of range
        ZenTouch z;
        go(z, {{0, true, 800, 800}}, 10);
        uint8_t p[61]; shot(p, {{0, true, 800, 800}}, 30);
        ZenTouch::Reports r; z.convert(p, 60, r);
        assert(r.count == 1 && rep(r, 0).buttons == 0);
        go(z, {{0, true, 800, 800}}, 50);
        shot(p, {{1, true, 800, 800}, {1, true, 900, 900}}, 70); z.convert(p, 61, r);
        assert(r.count == 1 && rep(r, 0).buttons == 0);
        r.count = 0; shot(p, {{0, true, ZenTouch::kMaxX + 1, 0}}, 90); z.convert(p, 61, r);
        assert(r.count == 0);                                               // nothing was down, nothing to let go
        shot(p, {{0, true, 1, 1}}, 100); p[0] = 4; z.convert(p, 61, r);
        assert(r.count == 0);
        shot(p, {{0, true, 1, 1}}, 100); p[60] = 6; z.convert(p, 61, r);
        assert(r.count == 0);
    }
    {   // the descriptor: one mouse application, report 1 of 8 bytes (64 bits with the ID)
        const uint8_t *d = ZenTouch::kDescriptor; const size_t n = sizeof(ZenTouch::kDescriptor);
        int depth = 0; unsigned size = 0, count = 0, bits = 0; bool inItem = false;
        for (size_t i = 0; i < n;) {
            const uint8_t h = d[i], len = h & 3 ? (h & 3) == 3 ? 4 : h & 3 : 0, tag = h >> 4 & 15, type = h >> 2 & 3;
            assert(i + 1 + len <= n);
            unsigned v = 0; for (unsigned k = 0; k < len; ++k) v |= d[i + 1 + k] << (8 * k);
            if (type == 0 && tag == 0xa) ++depth;
            if (type == 0 && tag == 0xc) --depth;
            if (type == 1 && tag == 7) size = v;
            if (type == 1 && tag == 9) count = v;
            if (type == 0 && tag == 8) bits += size * count;
            (void)inItem;
            i += 1 + len;
        }
        assert(depth == 0);
        assert(bits == 8 * (ZenTouch::kReport - 1));
    }
    return 0;
}
