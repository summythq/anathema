// scancheck.cpp: host test of the display pipe's frame logic (src/kext/scanq.h), built and run by build.sh.
// SPDX-License-Identifier: MIT
#include <stdio.h>
#include <initializer_list>
#include "../src/kext/scanq.h"
#include "../src/kext/scantimes.h"

static int fails;
#define CHECK(c) do { if (!(c)) { fprintf(stderr, "scancheck: FAILED %s (line %d)\n", #c, __LINE__); fails++; } } while (0)

int main()
{
    ScanQ<int> q = {};
    int f = 0, d = 0;
    uint64_t ds = 9;
    bool late;

    CHECK(!q.take(&f) && q.done(0, 0, &late) && !late);
    CHECK(q.put(10, 100, &d, &ds) == 1 && !ds && !q.done(1, 100, &late));
    CHECK(q.take(&f) && f == 10 && !q.done(1, 100, &late) && !q.take(&f));
    // a second one waits, a third replaces it: the second is done, the first still being copied
    CHECK(q.put(11, 200, &d, &ds) == 2 && !ds);
    CHECK(q.put(12, 300, &d, &ds) == 3 && ds == 2 && d == 11);
    CHECK(q.done(2, 300, &late) && !late && !q.done(1, 300, &late) && !q.done(3, 300, &late));
    CHECK(!q.take(&f));
    CHECK(q.finish() == 1 && q.done(1, 300, &late) && !late && !q.done(3, 300, &late));
    CHECK(q.take(&f) && f == 12 && q.finish() == 3 && q.done(3, 300, &late));
    // release: the waiting frame goes, the one being copied stays until it ends
    q.put(13, 400, &d, &ds); q.take(&f); q.put(14, 400, &d, &ds);
    CHECK(q.clear(&d) == 5 && d == 14 && q.done(5, 400, &late) && !q.done(4, 400, &late) && !q.clear(&d));
    // a copy or a wait that hangs is given up after the limit and not before
    CHECK(!q.done(4, 400 + kScanGiveUpNs - 1, &late) && !late);
    CHECK(q.done(4, 400 + kScanGiveUpNs, &late) && late);
    q.put(15, 1000, &d, &ds);
    CHECK(!q.done(6, 1000 + kScanGiveUpNs - 1, &late) && q.done(6, 1000 + kScanGiveUpNs, &late) && late);

    // never past the end of the surface's memory
    CHECK(scan_rows(4, 3, 16, 48) == 3 && scan_rows(4, 3, 16, 47) == 2 && scan_rows(4, 3, 16, 15) == 0);
    CHECK(scan_rows(4, 3, 20, 56) == 3 && scan_rows(4, 3, 20, 55) == 2);
    CHECK(scan_rows(4, 3, 15, 999) == 0 && scan_rows(0, 3, 16, 999) == 0 && scan_rows(4, 0, 16, 999) == 0);
    CHECK(scan_rows(0xffffffffu, 2, 0xffffffffu, ~0ULL) == 0);

    // windows: every row once, in order, inside its window, and none larger than allowed unless one row is
    for (uint32_t stride : { 7680u, 10240u, 7684u, 4096u, 2000000u })
        for (uint64_t base : { 0ULL, 64ULL, 4095ULL, 70000ULL }) {
            const uint32_t px = stride / 4 - 1, rows = 1440;
            uint32_t y = 0, n;
            for (uint64_t start, len; y < rows; y += n) {
                const uint64_t off = base + (uint64_t)y * stride;
                n = scan_window(off, px, stride, rows - y, 1 << 20, &start, &len);
                CHECK(n && n <= rows - y && !(start & 4095) && start <= off && off - start < 4096);
                CHECK(off + (uint64_t)(n - 1) * stride + px * 4ULL == start + len && (len <= 1 << 20 || n == 1));
                CHECK(n == rows - y || len + stride > 1 << 20);
                if (!n) break;
            }
            CHECK(y == rows);
        }

    // where the time went: the stages add up to the gap, what overlaps counts once, and the longest gaps are kept in order
    {
        ScanGaps g;
        g.begin(7000000, 0);
        ScanTimes t = { 90, 100, 200, 300, 400, 500, 600 };
        g.add(t); CHECK(!g.n && g.last == 600);                                     // the first has none before it
        t = { 500, 550, 900, 1000, 1200, 1250, 1600 }; g.add(t);                    // begun while the one before was copied
        CHECK(g.n == 1 && g.total == 1000 && !g.sum[SCAN_BEFORE] && g.sum[SCAN_DRAWING] == 400 && g.sum[SCAN_HELD] == 200 && g.sum[SCAN_FLIP] == 50 && g.sum[SCAN_COPY] == 350);
        CHECK(g.worst[0].card == 350 && g.worst[0].blank == 50 && g.bin[0] == 1);
        t = { 0, 0, 0, 1700, 1700, 1700, 1800 }; g.add(t);                          // nothing known of the drawing
        CHECK(g.sum[SCAN_BEFORE] == 100 && g.cards == 1 && g.worst[1].gap == 200);
        t = { 0, 0, 0, 0, 0, 0, 1800 + kScanPauseNs + 1 }; g.add(t); CHECK(g.n == 2 && g.pauses == 1 && g.pauseMax == kScanPauseNs + 1);
        uint64_t at = t.done, r = 1;
        for (int i = 0; i < 500; i++) { r = r * 6364136223846793005ull + 1442695040888963407ull; at += 1000000 + (r >> 33) % 60000000; t = { at - 9, at - 8, at - 7, at - 6, at - 5, at - 4, at }; g.add(t); }
        uint64_t s = 0, bins = 0;
        for (uint64_t x : g.sum) s += x;
        for (uint64_t x : g.bin) bins += x;
        CHECK(s == g.total && bins == g.n && g.n == 502 && g.kept == ScanGaps::WORST);
        for (uint32_t i = 1; i < g.kept; i++) CHECK(g.worst[i - 1].gap >= g.worst[i].gap);
        CHECK(g.worst[0].gap > 58000000 && g.bin[7] > 50);
    }

    uint32_t in[2] = { 0x3ff00000u, 0x000ffc00u | 0x3ffu }, out[3] = { 0, 0, 7 };
    scan_line(out, in, 2, true);
    CHECK(out[0] == 0xffff0000u && out[1] == 0xff00ffffu && out[2] == 7);
    scan_line(out, in, 1, false);
    CHECK(out[0] == in[0] && out[1] == 0xff00ffffu);
    CHECK(scan_format('BGRA') && scan_format('BGRX') && scan_format(0) && scan_format('l10r') && scan_format('w30r'));
    CHECK(!scan_format('RGhA') && scan_ten('l10r') && !scan_ten('BGRA'));

    if (!fails) puts("scancheck: ok");
    return fails != 0;
}
