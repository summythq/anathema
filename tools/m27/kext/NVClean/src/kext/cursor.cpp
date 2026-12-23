// cursor.cpp: see cursor.h.
//
// The position goes to the head's cursor channel (NVC57A): SetCursorHotSpotPointOut, then Update, each when Free says there is
// room, as MoveCursorC5 in NVIDIA's modesetting core does. That channel is its own: it waits for no flip and no frame. Where
// NVIDIA's code waits up to 0.1 s for room, this keeps the position and tries again from the timer.
//
// The picture is a surface in the core channel: only the modesetting core changes it, under its lock (nvc_cursor_show). Four
// slots: a slot is not written again before the head has certainly stopped reading it.
//
// Hidden is a position outside the screen. IOFramebuffer hides and shows the pointer around every change of picture, so a
// hide counts only after HIDE_NS. A new picture may have another hot spot: the position waits up to HOLD_NS for it.
// SPDX-License-Identifier: MIT
#include <IOKit/IOLocks.h>
#include "cursor.h"

static const uint64_t MS = 1000000, HIDE_NS = 25 * MS, HOLD_NS = 50 * MS, STUCK_NS = 1000 * MS, RETRY_NS = 100 * MS,
    STATS_NS = 2000 * MS, NOT_ARMED = ~0ull;
enum { FREE = 0x008 / 4, UPDATE = 0x200 / 4, POINT_OUT = 0x208 / 4, TRIES = 5 };

struct Picture { uint32_t *px, w, h; };

struct HwCursor {
    nvc_cursor_hw hw;
    int32_t width, height;
    uint64_t frameNs;
    CursorLostFn *lost;
    CursorStatsFn *report;
    void *ctx;
    IOSimpleLock *lock;             // everything below
    mk_timer *timer;
    uint64_t armedFor;              // when the timer will run; NOT_ARMED: not armed
    bool busy, again;               // the timer's function is running; it was called meanwhile
    bool dead, told;
    // the picture: being filled by IOFramebuffer, complete, with the timer's thread, on the plane
    Picture fill, ready, work, shown;
    uint32_t wanted, taken, done;   // counts of pictures: complete, taken by the timer's thread, on the plane
    uint64_t wantedAt, retryAt;
    uint32_t tries;
    struct { uint32_t w, h; uint64_t freeAt; } slot[CUR_SLOTS];
    int at;                         // the slot on the plane
    // the position
    int32_t x, y;
    bool visible;
    uint64_t hideAt;                // while hidden: when it counts
    uint32_t written;               // the last position the plane took
    bool haveWritten;
    uint64_t stuckSince;
    CursorStats n;
    uint64_t statsAt;
    uint32_t statsMoves;
};

// The lock is held. An earlier run is kept.
static void arm(HwCursor *c, uint64_t now, uint64_t at)
{
    if (c->busy && at <= now) { c->again = true; return; }
    if (c->armedFor <= at) return;
    c->armedFor = at;
    mk_timer_arm(c->timer, at <= now ? 0 : (at - now + 999) / 1000);
}

static uint32_t point(int32_t x, int32_t y) { return (uint32_t)(uint16_t)x | (uint32_t)(uint16_t)y << 16; }
static int32_t clamp(int32_t v, int32_t lo, int32_t hi) { return v < lo ? lo : v > hi ? hi : v; }

// The lock is held: brings the plane to where the pointer is wanted, or arms the timer for it.
static void place(HwCursor *c, uint64_t now)
{
    if (c->dead) return;
    uint32_t to;
    if (c->visible) {
        if (c->wanted != c->done && now < c->wantedAt + HOLD_NS) { arm(c, now, c->wantedAt + HOLD_NS); return; }
        to = point(clamp(c->x, -CUR_DIM, c->width), clamp(c->y, -CUR_DIM, c->height));
    } else {
        if (now < c->hideAt) { arm(c, now, c->hideAt); return; }
        to = point(-c->width, -c->height);
    }
    if (c->haveWritten && to == c->written && !c->stuckSince) return;
    if (c->hw.pio[FREE] & 0x3f) {
        c->hw.pio[POINT_OUT] = to;
        if (c->hw.pio[FREE] & 0x3f) {
            c->hw.pio[UPDATE] = 0;          // no flip lock pin, no interlock: at the next chance
            c->written = to;
            c->haveWritten = true;
            c->stuckSince = 0;
            c->n.moves++;
            if (!c->visible) c->n.hides++;
            return;
        }
    }
    if (!c->stuckSince) { c->stuckSince = now ? now : 1; c->n.late++; }
    arm(c, now, now + (now - c->stuckSince > 20 * MS ? 10 * MS : MS));
}

static bool samePicture(const Picture &a, const Picture &b)
{
    return a.w == b.w && a.h == b.h && a.w && !mk_memcmp(a.px, b.px, (size_t)a.w * a.h * 4);
}

// convertCursorImage gives straight alpha; the plane blends premultiplied pixels, as NVIDIA's own drivers have it do.
static inline uint32_t premultiplied(uint32_t p)
{
    const uint32_t a = p >> 24;
    if (a == 255) return p;
    const uint32_t rb = (p & 0xff00ff) * a + 0x800080, g = (p & 0xff00) * a + 0x8000;      // rounded p * a / 255
    return a << 24 | ((rb + (rb >> 8 & 0xff00ff)) >> 8 & 0xff00ff) | ((g + (g >> 8 & 0xff00)) >> 8 & 0xff00);
}

// Into video memory: the picture's rows, and zeros where the slot's last picture was larger. false: it did not land.
static bool upload(HwCursor *c, int s, const Picture &p)
{
    const uint32_t ow = c->slot[s].w, oh = c->slot[s].h, h = p.h > oh ? p.h : oh;
    volatile uint32_t *to = c->hw.slot[s];
    for (uint32_t y = 0; y < h; y++) {
        const uint32_t w = y < p.h ? p.w : 0, all = y < oh && ow > w ? ow : w;
        for (uint32_t x = 0; x < all; x++) to[y * CUR_DIM + x] = x < w ? premultiplied(p.px[y * p.w + x]) : 0;
    }
    c->slot[s].w = p.w; c->slot[s].h = p.h;
    __asm__ volatile("sfence" ::: "memory");
    const uint32_t last = (p.h - 1) * CUR_DIM + p.w - 1;
    return to[last] == premultiplied(p.px[p.w * p.h - 1]);         // the read waits for the writes, too
}

static void swap(Picture &a, Picture &b) { Picture t = a; a = b; b = t; }

static void tick(void *arg)
{
    HwCursor *c = (HwCursor *)arg;
    IOInterruptState i = IOSimpleLockLockDisableInterrupt(c->lock);
    c->armedFor = NOT_ARMED;
    if (c->busy) { c->again = true; IOSimpleLockUnlockEnableInterrupt(c->lock, i); return; }
    c->busy = true;
    do {
        c->again = false;
        uint64_t now = mk_now_ns();
        if (c->dead) break;
        if (c->wanted != c->done && now >= c->retryAt) {
            int s = -1;
            uint64_t next = NOT_ARMED;
            for (int k = 0; k < CUR_SLOTS; k++) {
                if (k == c->at) continue;
                if (c->slot[k].freeAt <= now) { s = k; break; }
                if (c->slot[k].freeAt < next) next = c->slot[k].freeAt;
            }
            if (c->taken != c->wanted) { swap(c->ready, c->work); c->taken = c->wanted; }
            const uint32_t take = c->taken;
            const bool same = samePicture(c->work, c->shown);
            if (!same && s < 0) arm(c, now, next);
            else {
                bool ok = same;
                if (!same) {
                    IOSimpleLockUnlockEnableInterrupt(c->lock, i);
                    ok = upload(c, s, c->work) && nvc_cursor_show(s) == 0;
                    i = IOSimpleLockLockDisableInterrupt(c->lock);
                    now = mk_now_ns();
                }
                if (ok) {
                    if (same) c->n.same++;
                    else {
                        // the head goes over at its next frame; until then it may read the old slot
                        c->slot[c->at].freeAt = now + 2 * c->frameNs + MS;
                        c->at = s;
                        swap(c->work, c->shown);
                        c->n.pictures++;
                    }
                    c->done = take;
                    c->tries = 0;
                    c->retryAt = 0;
                    if (c->wanted != c->done) c->again = true;
                } else {
                    c->n.refused++;
                    c->slot[s].freeAt = now + 2 * c->frameNs + MS;      // it may have been taken after all
                    c->retryAt = now + RETRY_NS;
                    if (++c->tries >= TRIES) c->dead = true;
                    else arm(c, now, c->retryAt);
                }
            }
        } else if (c->wanted != c->done) arm(c, now, c->retryAt);
        place(c, now);
        if (c->stuckSince && now - c->stuckSince > STUCK_NS) c->dead = true;
        if (now >= c->statsAt && c->statsMoves != c->n.moves) {
            const CursorStats n = c->n;
            c->statsMoves = n.moves;
            c->statsAt = now + STATS_NS;
            IOSimpleLockUnlockEnableInterrupt(c->lock, i);
            c->report(c->ctx, &n);
            i = IOSimpleLockLockDisableInterrupt(c->lock);
        }
    } while (c->again && !c->dead);
    const bool tell = c->dead && !c->told;
    c->told = c->dead;
    c->busy = false;                        // under the same lock as the look at again: nothing is missed
    const CursorStats n = c->n;
    IOSimpleLockUnlockEnableInterrupt(c->lock, i);
    if (tell) {
        mk_log("hardware cursor: off, the card %s (%u moves, %u pictures, %u refused): macOS draws the pointer from now on",
               c->stuckSince ? "takes no positions" : "refuses pictures", n.moves, n.pictures, n.refused);
        const bool gone = nvc_cursor_show(-1) == 0;     // never two pointers
        if (!c->stuckSince && (c->hw.pio[FREE] & 0x3f)) {
            c->hw.pio[POINT_OUT] = point(-c->width, -c->height);
            c->hw.pio[UPDATE] = 0;
        } else if (!gone) mk_log("hardware cursor: its last picture could not be taken away");
        c->report(c->ctx, &n);
        c->lost(c->ctx);
    }
}

HwCursor *cur_create(const nvc_cursor_hw *hw, uint32_t width, uint32_t height, uint32_t refreshMilliHz, CursorLostFn *lost,
                     CursorStatsFn *stats, void *ctx)
{
    HwCursor *c = (HwCursor *)mk_alloc(sizeof(HwCursor));
    if (!c) return nullptr;
    c->hw = *hw;
    c->width = (int32_t)width; c->height = (int32_t)height;
    c->frameNs = 1000000000000ull / (refreshMilliHz ? refreshMilliHz : 60000);
    c->lost = lost; c->report = stats; c->ctx = ctx;
    c->armedFor = NOT_ARMED;
    c->at = 0;                  // the empty picture of the start (nvc_cursor_plane)
    bool ok = (c->lock = IOSimpleLockAlloc()) && (c->timer = mk_timer_alloc(tick, c));
    Picture *all[] = { &c->fill, &c->ready, &c->work, &c->shown };
    for (Picture *p : all)
        ok = ok && (p->px = (uint32_t *)mk_alloc(CUR_DIM * CUR_DIM * 4));
    if (ok) return c;
    cur_destroy(c);
    return nullptr;
}

void cur_destroy(HwCursor *c)
{
    if (!c) return;
    if (c->lock) {
        IOInterruptState i = IOSimpleLockLockDisableInterrupt(c->lock);
        c->dead = c->told = true;
        IOSimpleLockUnlockEnableInterrupt(c->lock, i);
    }
    if (c->timer) { mk_timer_cancel_wait(c->timer); mk_timer_free(c->timer); }
    Picture *all[] = { &c->fill, &c->ready, &c->work, &c->shown };
    for (Picture *p : all) if (p->px) mk_free(p->px, CUR_DIM * CUR_DIM * 4);
    if (c->lock) IOSimpleLockFree(c->lock);
    mk_free(c, sizeof(HwCursor));
}

uint32_t *cur_buffer(HwCursor *c) { return c->fill.px; }

bool cur_picture(HwCursor *c, uint32_t w, uint32_t h)
{
    if (!w || !h || w > CUR_DIM || h > CUR_DIM) return false;
    IOInterruptState i = IOSimpleLockLockDisableInterrupt(c->lock);
    const bool ok = !c->dead;
    if (ok) {
        const uint64_t now = mk_now_ns();
        c->fill.w = w; c->fill.h = h;
        swap(c->fill, c->ready);
        // a stream of pictures must not hold the position for ever: the first one not shown yet counts
        if (c->wanted == c->done) c->wantedAt = now;
        c->wanted++;
        arm(c, now, now);
    }
    IOSimpleLockUnlockEnableInterrupt(c->lock, i);
    return ok;
}

bool cur_state(HwCursor *c, int32_t x, int32_t y, bool visible)
{
    IOInterruptState i = IOSimpleLockLockDisableInterrupt(c->lock);
    const bool ok = !c->dead;
    if (ok) {
        const uint64_t now = mk_now_ns();
        if (!visible && c->visible) c->hideAt = now + HIDE_NS;
        c->x = x; c->y = y; c->visible = visible;
        place(c, now);
        if (now >= c->statsAt && c->statsMoves != c->n.moves) arm(c, now, now);
        const uint64_t us = (mk_now_ns() - now) / 1000;
        if (us > c->n.worstUs) c->n.worstUs = (uint32_t)us;
    }
    IOSimpleLockUnlockEnableInterrupt(c->lock, i);
    return ok;
}

bool cur_works(HwCursor *c)
{
    if (!c) return false;
    IOInterruptState i = IOSimpleLockLockDisableInterrupt(c->lock);
    const bool ok = !c->dead;
    IOSimpleLockUnlockEnableInterrupt(c->lock, i);
    return ok;
}
