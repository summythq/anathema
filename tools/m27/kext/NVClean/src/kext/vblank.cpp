// vblank.cpp: see vblank.h.
//
// The card's callback runs inside RM's interrupt handling: it notes the time and wakes the thread here, which decides
// (vblpace.h) and calls the listeners. Nothing here is part of the interrupt's own accounting (irqguard.h): RM claims the
// blank's interrupt as it claims any other, and a blank that stops coming is replaced by the timer.
// SPDX-License-Identifier: MIT
#include <IOKit/IOLib.h>
#include <IOKit/IOLocks.h>
#include <kern/sched_prim.h>
#include "vblank.h"
#include "vblpace.h"

enum { LISTENERS = 8 };
extern volatile uint64_t nvc_blank_at;   // scanpipe.cpp: the last blank there was, to say how long after it WindowServer begins a frame
static const uint64_t SECOND = 1000000000ull;

struct Listener { void (*proc)(void *, void *); void *target, *ref; bool used, on; };

struct Vblank {
    IOSimpleLock *lock;                 // everything below
    Listener who[LISTENERS];
    uint32_t on;                        // listeners that are on
    int calling;                        // the listener being called; -1
    thread_t thread;
    bool asleep, quit, ended;
    uint64_t signalAt; uint32_t signals, taken;         // the card's callback: the last time, how many, how many seen here
    VblPace pace;
    bool asked;                         // the card was asked for its signal and said yes
    VblReportFn *report;
    void *ctx;
    // for the report
    uint64_t toCard, toTimer;           // blanks given to listeners, by who made them
    uint64_t saidAt, lastAt, shortest, longest;
    uint64_t onAt, onNs, onBlanks;      // since the last report: how long somebody listened, and what they got
};

static void poke(Vblank *v) { if (v->asleep) { v->asleep = false; thread_wakeup(&v->asleep); } }

// Inside RM's interrupt handling.
static void fromCard(void *arg, uint64_t now)
{
    Vblank *v = (Vblank *)arg;
    IOInterruptState i = IOSimpleLockLockDisableInterrupt(v->lock);
    v->signalAt = nvc_blank_at = now;
    v->signals++;
    poke(v);
    IOSimpleLockUnlockEnableInterrupt(v->lock, i);
}

// The display pipe listens only while something moves, so the rate is over the time in which somebody listened.
struct Said { VblPace p; uint32_t signals, on; uint64_t card, timer, ns, blanks, lo, hi; };
static void say(Vblank *v, const Said &d)
{
    char t[256];
    const uint64_t ms = d.ns / 1000000, rate = ms ? d.blanks * 10000 / ms : 0;
    snprintf(t, sizeof(t), "from %s, %llu.%llu a second in %llu ms of listening, %llu to %llu us apart; given: card %llu, timer %llu; card's signals %u, not used %llu, lost %u, filled in %u, listeners on %u",
             d.p.card ? "the card" : v->asked ? "the timer (the card is silent)" : "the timer", rate / 10, rate % 10, ms, d.lo / 1000, d.hi / 1000,
             d.card, d.timer, d.signals, d.p.extra, d.p.lost, d.p.filled, d.on);
    v->report(v->ctx, t, d.card, d.timer);
}

static void run(void *arg)
{
    Vblank *v = (Vblank *)arg;
    bool wasOn = false, wasCard = false;
    IOInterruptState i = IOSimpleLockLockDisableInterrupt(v->lock);
    v->thread = current_thread();
    if (!v->pace.last) v->pace.begin(v->pace.period, mk_now_ns());
    v->saidAt = v->pace.last;
    bool first = true;                  // say at once that it is there, also when nobody listens yet
    while (!v->quit) {
        uint64_t now = mk_now_ns();
        if (v->on && !wasOn) { v->pace.resume(now); v->lastAt = 0; v->onAt = now; }
        if (!v->on && wasOn) v->onNs += now - v->onAt;
        wasOn = v->on != 0;
        bool blank = false;
        if (v->signals != v->taken) {
            v->taken = v->signals;
            blank = v->pace.signal(v->signalAt);
        } else if (v->on) {
            blank = v->pace.timeout(now);
        }
        if (blank && v->on) {
            if (v->lastAt) {
                const uint64_t gap = v->pace.last - v->lastAt;
                if (!v->shortest || gap < v->shortest) v->shortest = gap;
                if (gap > v->longest) v->longest = gap;
            }
            v->lastAt = v->pace.last;
            if (!v->pace.card) nvc_blank_at = v->pace.last;
            if (v->pace.card) v->toCard++; else v->toTimer++;
            v->onBlanks++;
            for (int k = 0; k < LISTENERS; k++) {
                const Listener l = v->who[k];
                if (!l.used || !l.on) continue;
                v->calling = k;
                IOSimpleLockUnlockEnableInterrupt(v->lock, i);
                l.proc(l.target, l.ref);
                i = IOSimpleLockLockDisableInterrupt(v->lock);
                v->calling = -1;
            }
        }
        const bool turned = v->pace.card != wasCard;
        now = mk_now_ns();
        if (turned || first || (v->on && now - v->saidAt >= SECOND)) {
            first = false;
            if (wasOn) { v->onNs += now - v->onAt; v->onAt = now; }
            const Said d = { v->pace, v->signals, v->on, v->toCard, v->toTimer, v->onNs, v->onBlanks, v->shortest, v->longest };
            v->shortest = v->longest = v->onNs = v->onBlanks = 0;
            v->saidAt = now;
            wasCard = d.p.card;
            IOSimpleLockUnlockEnableInterrupt(v->lock, i);
            if (turned) mk_log("vertical blank: from %s now (%u signals of the card, lost %u times)", d.p.card ? "the card" : "the timer", d.signals, d.p.lost);
            say(v, d);
            i = IOSimpleLockLockDisableInterrupt(v->lock);
            continue;                   // time has passed
        }
        if (v->signals != v->taken || v->quit) continue;
        uint64_t at = now + SECOND;     // nobody listens: now and then, for the card's rhythm alone
        if (v->on) at = v->pace.until();
        if (at <= now) continue;
        uint64_t deadline;
        nanoseconds_to_absolutetime(at - now, &deadline);
        v->asleep = true;
        assert_wait_deadline_with_leeway(&v->asleep, THREAD_UNINT, TIMEOUT_URGENCY_SYS_CRITICAL, mach_absolute_time() + deadline, 0);
        IOSimpleLockUnlockEnableInterrupt(v->lock, i);
        thread_block(THREAD_CONTINUE_NULL);
        i = IOSimpleLockLockDisableInterrupt(v->lock);
        v->asleep = false;
    }
    v->ended = true;
    IOSimpleLockUnlockEnableInterrupt(v->lock, i);
}

static uint64_t frame(uint32_t milliHz) { return 1000000000000ull / (milliHz < 10000 || milliHz > 1000000 ? 60000 : milliHz); }

Vblank *vbl_create(uint32_t refreshMilliHz, VblReportFn *report, void *ctx)
{
    Vblank *v = (Vblank *)mk_alloc(sizeof(*v));
    if (!v) return nullptr;
    v->lock = IOSimpleLockAlloc();
    v->report = report; v->ctx = ctx;
    v->calling = -1;
    v->pace.period = frame(refreshMilliHz);
    if (!v->lock || mk_thread_start(run, v)) {
        if (v->lock) IOSimpleLockFree(v->lock);
        mk_free(v, sizeof(*v));
        return nullptr;
    }
    return v;
}

void vbl_lit(Vblank *v, uint32_t refreshMilliHz, bool askCard)
{
    if (!v) return;
    const uint64_t period = frame(refreshMilliHz);
    IOInterruptState i = IOSimpleLockLockDisableInterrupt(v->lock);
    v->pace.begin(period, mk_now_ns());
    poke(v);
    IOSimpleLockUnlockEnableInterrupt(v->lock, i);
    v->asked = askCard && nvc_vblank_start(fromCard, v) == 0;
    mk_log("vertical blank: a frame is %llu us; %s", period / 1000, v->asked ? "the card is asked for its signal, the timer goes first" :
           askCard ? "the card gives no signal: the timer" : "the timer (nvc_vbl=2)");
}

void vbl_destroy(Vblank *v)
{
    if (!v) return;
    nvc_vblank_stop();
    bool over = false;
    while (!over) {
        IOInterruptState i = IOSimpleLockLockDisableInterrupt(v->lock);
        v->quit = true;
        poke(v);
        over = v->ended;
        IOSimpleLockUnlockEnableInterrupt(v->lock, i);
        if (!over) mk_sleep_ms(1);
    }
    IOSimpleLockFree(v->lock);
    mk_free(v, sizeof(*v));
}

void *vbl_add(Vblank *v, void (*proc)(void *, void *), void *target, void *ref)
{
    void *got = nullptr;
    if (!v || !proc) return nullptr;
    IOInterruptState i = IOSimpleLockLockDisableInterrupt(v->lock);
    for (int k = 0; k < LISTENERS && !got; k++) {
        if (v->who[k].used || v->calling == k) continue;
        v->who[k] = { proc, target, ref, true, false };
        got = &v->who[k];
    }
    IOSimpleLockUnlockEnableInterrupt(v->lock, i);
    return got;
}

static int index(Vblank *v, void *which)
{
    for (int k = 0; v && k < LISTENERS; k++) if (which == &v->who[k]) return k;
    return -1;
}

bool vbl_set(Vblank *v, void *which, bool on)
{
    const int k = index(v, which);
    if (k < 0) return false;
    IOInterruptState i = IOSimpleLockLockDisableInterrupt(v->lock);
    Listener &l = v->who[k];
    if (l.used && l.on != on) {
        l.on = on;
        if (on) { if (!v->on++) poke(v); } else v->on--;
    }
    IOSimpleLockUnlockEnableInterrupt(v->lock, i);
    return true;
}

bool vbl_remove(Vblank *v, void *which)
{
    const int k = index(v, which);
    if (k < 0) return false;
    vbl_set(v, which, false);
    for (bool busy = true; busy;) {
        IOInterruptState i = IOSimpleLockLockDisableInterrupt(v->lock);
        v->who[k].used = false;
        busy = v->calling == k && current_thread() != v->thread;
        IOSimpleLockUnlockEnableInterrupt(v->lock, i);
        if (busy) mk_sleep_ms(1);
    }
    return true;
}
