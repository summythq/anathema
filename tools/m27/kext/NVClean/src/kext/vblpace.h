// vblpace.h: when is the next vertical blank to be reported, and by whose word: the card's or a timer's?
//
// The card's own signal comes through its interrupt. That can be late, switched off (irqguard.h) or never come at all, and
// whoever waits for a blank (WindowServer's display pipe, IOFramebuffer's cursor) must not wait for ever. So the timer runs
// first; the card takes over once it has shown a steady rhythm, and loses its place when it is silent for a few frames.
// Only arithmetic, so that tools/blankcheck.cpp can run it on the build machine. Times in nanoseconds.
// SPDX-License-Identifier: MIT
#pragma once
#include <stdint.h>

struct VblPace {
    enum { STEADY = 10, CHANCES = 5 };  // blanks in rhythm before the card is believed; how often it may lose its place
    uint64_t period;
    bool card;                          // whose word counts now
    uint64_t last;                      // the last blank reported
    uint64_t next;                      // the timer's next one
    uint64_t cardLast;
    uint32_t steady, lost, filled;      // filled: single blanks of the card that the timer gave
    uint64_t byCard, byTimer, extra;    // reported; and signals of the card that were not (too early, or while the timer counts)

    void begin(uint64_t periodNs, uint64_t now)
    {
        *this = VblPace();
        period = periodNs; last = now; next = now + periodNs;
    }
    uint64_t patience() const { return period * 3 > 25000000ull ? period * 3 : 25000000ull; }
    // Until when to sleep if the card says nothing. One missing signal is filled in half a frame later; the card keeps its place meanwhile.
    uint64_t until() const { return card ? last + period + period / 2 : next; }
    // Nobody listened for a while: no blanks are owed for that time.
    void resume(uint64_t now)
    {
        if (card && cardLast + patience() < now) { card = false; steady = 0; }
        if (card) return;               // its rhythm went on: the next one is due when it comes, not half a frame later
        if (last < now) last = now;
        if (next < now) next = now + period;
    }
    // The card's signal, at that time. true: report a blank.
    bool signal(uint64_t at)
    {
        const uint64_t gap = at > cardLast ? at - cardLast : 0;
        cardLast = at;
        if (card) {
            if (at < last + period / 2) { extra++; return false; }
            last = at; byCard++;
            return true;
        }
        extra++;
        // a frame's length apart, give or take a quarter: the rate WindowServer has been told
        steady = gap > period * 3 / 4 && gap < period * 5 / 4 ? steady + 1 : 0;
        if (steady < STEADY || lost >= CHANCES) return false;
        card = true;
        if (at < last + period / 2) return false;
        extra--; last = at; byCard++;
        return true;
    }
    // The time until() gave has come without a signal. true: report a blank.
    bool timeout(uint64_t now)
    {
        if (now < until()) return false;
        if (card && now < cardLast + patience()) {      // the blank was there, only its signal was not
            filled++; byTimer++;
            last += period;
            if (last + period <= now) last = now;       // we are late ourselves
            return true;
        }
        if (card) { card = false; steady = 0; lost++; next = now; }
        last = now; byTimer++;
        next += period;
        if (next <= now) next = now + period;
        return true;
    }
};
