// blankcheck.cpp: the rules for the vertical blank (src/kext/vblpace.h) and for a stuck interrupt (src/kext/irqguard.h), on
// the build machine. The clock is the test's own.
// SPDX-License-Identifier: MIT
#include <initializer_list>
#include <stdio.h>
#include "../src/kext/vblpace.h"
#include "../src/kext/irqguard.h"

static int checks, bad;
static void check(bool ok, const char *what) { checks++; if (!ok) { bad++; printf("blank: FAILED: %s\n", what); } }
static const uint64_t S = 1000000000ull, F = 6944444;   // 144 Hz

// A card that signals from..to, every step ns, each up to jitter ns late, twice at a time if twice; and the thread of vblank.cpp.
struct Run { VblPace p; uint64_t n = 0, longest = 0, shortest = ~0ull, at = 0; };
static void run(Run &r, uint64_t &now, uint64_t to, uint64_t step, uint64_t cardFrom, uint64_t cardTo, uint64_t jitter = 0, bool twice = false)
{
    uint64_t next = cardFrom, seed = 12345; bool second = false;
    auto blank = [&](uint64_t t) {
        if (r.at) { const uint64_t g = t - r.at; if (g > r.longest) r.longest = g; if (g < r.shortest) r.shortest = g; }
        r.at = t; r.n++;
    };
    uint64_t late = 0;
    while (now < to) {
        const uint64_t card = next < cardTo ? next + late : ~0ull, wait = r.p.until();
        if (card <= wait) {
            now = card > now ? card : now;
            if (r.p.signal(now)) blank(now);
            if (twice && !second) { second = true; late += 100000; continue; }
            second = false; next += step; seed = seed * 6364136223846793005ull + 1442695040888963407ull; late = jitter ? (seed >> 33) % jitter : 0;
        } else {
            now = wait > now ? wait : now;
            if (now >= to) break;
            if (r.p.timeout(now)) blank(now);
        }
    }
}
static bool near(uint64_t n, uint64_t want, uint64_t by) { return n + by >= want && n <= want + by; }

static void pace()
{
    uint64_t now = 5 * S, never = ~0ull;
    { Run r; r.p.begin(F, now); run(r, now, now + 10 * S, F, never, never);
      check(near(r.n, 1440, 1) && !r.p.byCard && r.longest == F && r.shortest == F, "no card: the timer alone, 144 a second, evenly"); }
    { Run r; const uint64_t t = now; r.p.begin(F, now); run(r, now, t + 10 * S, F, t + 3000000, never);
      check(near(r.n, 1440, 2) && r.p.byTimer <= 12 && r.p.lost == 0, "the card takes over after ten blanks and keeps its place");
      check(r.longest < F * 3 / 2 + 10000 && r.shortest >= F / 2, "without a hole or a double blank");
      const uint64_t n = r.n; run(r, now, t + 20 * S, F, never, never);
      check(near(r.n - n, 1440, 5) && r.longest <= F * 3 / 2 + 10000 && r.p.lost == 1 && !r.p.card, "the card falls silent: the timer goes on after a frame and a half");
      r.longest = 0; run(r, now, t + 30 * S, F, now + 1000000, never);
      check(r.p.card && r.longest < F * 3 / 2 + 10000, "it comes back and takes over again"); }
    { Run r; const uint64_t t = now; r.p.begin(F, now); run(r, now, t + 10 * S, F, t, never, 0, true);
      check(near(r.n, 1440, 3) && r.shortest >= F / 2, "two signals for one blank: one is not used"); }
    { Run r; const uint64_t t = now; r.p.begin(F, now); run(r, now, t + 10 * S, F, t, never, F / 5);
      check(near(r.n, 1440, 3) && r.p.card && r.p.lost == 0, "signals up to a fifth of a frame late"); }
    { Run r; const uint64_t t = now; r.p.begin(F, now); run(r, now, t + 10 * S, S / 60, t, never);
      check(near(r.n, 1440, 1) && !r.p.byCard, "a card at another rate than the mode's is not believed"); }
    { Run r; r.p.begin(F, now);
      for (int i = 0; i < 20; i++) { const uint64_t t = now; run(r, now, t + S / 2, F, t, never); run(r, now, t + S, F, never, never); }
      check(r.p.lost == VblPace::CHANCES && near(r.n, 144 * 20, 20), "one that comes and goes is left alone after five times"); }
    { Run r; const uint64_t t = now; r.p.begin(F, now); run(r, now, t + S, F, t, never); r.n = 0;
      now += 100 * S; r.p.resume(now); run(r, now, now + S, F, never, never);
      check(near(r.n, 144, 1) && !r.p.card, "nobody listened for a while: no burst afterwards"); }
    { Run r; const uint64_t t = now; r.p.begin(F, now); run(r, now, t + S, F, t, never);
      now = r.p.last + F * 3 / 4; r.p.resume(now); const uint64_t next = r.p.last + F;
      check(r.p.card && r.p.signal(next), "somebody listens again a quarter of a frame before a blank: that one counts"); now = next; }
    for (uint32_t gone : { 1u, 2u }) { Run r; uint64_t t = now; r.p.begin(F, now); run(r, now, t + S, F, t, never); const uint32_t was = r.p.byTimer; r.longest = 0; r.shortest = ~0ull;
      for (int i = 0; i < 50; i++) { const uint64_t from = r.p.cardLast + (1 + gone) * F; run(r, now, from + 20 * F + F / 4, F, from, never); }
      check(r.p.card && !r.p.lost && r.p.filled == 50 * gone && r.p.byTimer == was + 50 * gone && r.longest <= F * 3 / 2 + 10000 && r.shortest >= F / 2,
            gone == 1 ? "a signal is missing now and then: the blank is there all the same, and the card keeps its place" : "two in a row"); }
    { Run r; r.p.begin(S / 60, now); run(r, now, now + 10 * S, S / 60, now, never); check(near(r.n, 600, 2) && r.p.card, "60 Hz"); }
}

// ours + empty calls a second, evenly mixed, for that many seconds. Returns how often it was switched off.
static uint32_t calls(IrqGuard &g, uint64_t &now, uint32_t ours, uint32_t empty, uint32_t seconds, uint64_t *first = nullptr)
{
    const uint32_t before = g.storms, all = ours + empty; const uint64_t t0 = now;
    for (uint32_t s = 0; s < seconds; s++)
        for (uint32_t i = 0, o = 0; i < all; i++) {
            now += S / all;
            if (g.off) { g.again(now); continue; }
            const bool work = (uint64_t)(i + 1) * ours / all > o;
            o += work;
            if (g.seen(work, now) && first && !*first) *first = now - t0;
        }
    return g.storms - before;
}

static void guard()
{
    uint64_t now = 5 * S;
    { IrqGuard g = {}; check(!calls(g, now, 144, 0, 60) && !g.allEmpty && !g.old, "the vertical blank alone changes nothing"); }
    { IrqGuard g = {}; check(!calls(g, now, 15000, 15000, 10) && g.old >= 9 && g.old <= 11, "15000 short submissions a second, each with an empty call: the old rule stopped here, this one goes on");
      check(g.worstEmpty >= 14000 && g.worstOurs >= 14000, "and the numbers for the report"); }
    { IrqGuard g = {}; check(!calls(g, now, 5000, 15000, 10), "three empty calls for each with work"); }
    { IrqGuard g = {}; check(!calls(g, now, 100, 1900, 10) && !g.old, "few empty calls, almost no work"); }
    { IrqGuard g = {}; uint64_t t = 0; check(calls(g, now, 144, 200000, 1, &t) == 1 && t < S / 50, "a stuck line is switched off within 20 ms, vertical blank or not"); }
    { IrqGuard g = {}; check(calls(g, now, 0, 200000, 1) == 1 && g.off, "and without one");
      check(!g.again(now - S / 2) , "not at once again"); }
    { IrqGuard g = {}; const uint32_t n = calls(g, now, 5000, 200000, 40); check(n >= 4 && n <= 6, "it stays stuck: tried again after 1, 2, 4, 8, 16 s"); }
    { IrqGuard g = {}; calls(g, now, 144, 200000, 1); calls(g, now, 15000, 10000, 20); check(g.storms == 1 && !g.off, "it was only for a moment: the interrupt is back"); }
}

int main()
{
    pace(); guard();
    printf("blank: %d checks, %d failed\n", checks, bad);
    return bad != 0;
}
