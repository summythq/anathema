// scantimes.h: where the time between two pictures on the screen went. An average hides the one picture that came late, so the longest gaps are kept,
// each with its stages. No locks and no IOKit here: tools/scancheck.cpp tests it on the build machine. The caller holds scanpipe.cpp's lock.
// SPDX-License-Identifier: MIT
#ifndef NVCLEAN_SCANTIMES_H
#define NVCLEAN_SCANTIMES_H
#include <stdint.h>

// One picture, in nanoseconds; 0: not known. "Drawing" is known only from a Metal layer that marks its surfaces (AGPU_TWIN_BUSY / IDLE).
struct ScanTimes {
    uint64_t blank;         // the last vertical blank macOS was given before begun
    uint64_t begun;         // the first drawing for it was given to the card
    uint64_t drawn;         // the card has finished it
    uint64_t shown;         // handed over by WindowServer
    uint64_t held;          // the wait for the drawing is over
    uint64_t free;          // the wait for the flip before it is over
    uint64_t done;          // copied, and the flip asked for
};

enum { SCAN_BEFORE, SCAN_DRAWING, SCAN_HELD, SCAN_FLIP, SCAN_COPY, SCAN_STAGES };
static const uint64_t kScanPauseNs = 500000000ULL;      // longer than this: nothing moved, not a late picture

struct ScanGap { uint64_t at, gap, stage[SCAN_STAGES], card, blank; };

struct ScanGaps {
    enum { WORST = 12, BINS = 8 };
    uint64_t period, since, last;       // last: when the picture before was done
    uint64_t n, total, sum[SCAN_STAGES], card, cards, pauses, pauseMax;
    uint64_t bin[BINS];                 // gaps of 0 (two in one refresh), 1, 2 ... 7 or more refreshes
    ScanGap worst[WORST];               // the longest first
    uint32_t kept;

    void begin(uint64_t periodNs, uint64_t now) { *this = ScanGaps(); period = periodNs ? periodNs : 16666667; since = now; }
    void add(const ScanTimes &t)
    {
        const uint64_t from = last;
        last = t.done;
        if (!from || t.done < from) return;
        ScanGap g = {};
        g.at = t.done; g.gap = t.done - from;
        if (g.gap > kScanPauseNs) { pauses++; if (g.gap > pauseMax) pauseMax = g.gap; return; }
        // what overlaps with the picture before counts from its end on, so the stages add up to the gap
        const uint64_t end[SCAN_STAGES] = { t.begun ? t.begun : t.shown, t.shown, t.held, t.free, t.done };
        uint64_t at = from;
        for (int i = 0; i < SCAN_STAGES; i++) {
            const uint64_t e = end[i] < at ? at : end[i] > t.done ? t.done : end[i];
            g.stage[i] = e - at;
            sum[i] += e - at;
            at = e;
        }
        if (t.begun && t.drawn > t.begun) { g.card = t.drawn - t.begun; card += g.card; cards++; }
        if (t.begun && t.blank && t.begun > t.blank) g.blank = t.begun - t.blank;
        n++; total += g.gap;
        const uint64_t b = (g.gap + period / 2) / period;
        bin[b < BINS ? b : BINS - 1]++;
        uint32_t k = kept < WORST ? kept++ : WORST;
        if (k == WORST) { if (worst[WORST - 1].gap >= g.gap) return; k = WORST - 1; }
        for (; k && worst[k - 1].gap < g.gap; k--) worst[k] = worst[k - 1];
        worst[k] = g;
    }
};
#endif
