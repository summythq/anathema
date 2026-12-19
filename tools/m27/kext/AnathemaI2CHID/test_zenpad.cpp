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
}
