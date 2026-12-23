// cursorcheck.cpp: src/kext/cursor.cpp against a model of the cursor plane, on the build machine.
//
// The model's head runs at 144 Hz and goes over to a new picture at a frame's start, as the card does; between, it reads the
// old slot. The clock is the test's own, so every run is the same; the last test uses real threads. Checked all the time: what
// the head reads never changes under it, and nothing sleeps, allocates or talks to the modesetting core with the lock held.
// SPDX-License-Identifier: MIT
#include <atomic>
#include <condition_variable>
#include <mutex>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <thread>
#include <time.h>
#include <IOKit/IOLocks.h>
#include "../../src/kext/cursor.h"

static int checks, bad;
static void check(bool ok, const char *what) { checks++; if (!ok) { bad++; printf("cursor: FAILED: %s\n", what); } }

// ---- the kernel ----
static bool threads;                            // the last test
static uint64_t now = 1000000000;
static thread_local int held;
static int underLock, logs;
struct IOSimpleLock { std::mutex m; };
IOSimpleLock *IOSimpleLockAlloc() { return new IOSimpleLock; }
void IOSimpleLockFree(IOSimpleLock *l) { delete l; }
IOInterruptState IOSimpleLockLockDisableInterrupt(IOSimpleLock *l)
{
    if (held) { printf("cursor: the lock taken twice\n"); abort(); }
    l->m.lock(); held = 1; return true;
}
void IOSimpleLockUnlockEnableInterrupt(IOSimpleLock *l, IOInterruptState) { held = 0; l->m.unlock(); }
static void mayBlock() { if (held) underLock++; }
static std::atomic<long> memory;
extern "C" {
void *mk_alloc(size_t n) { mayBlock(); memory += n; return calloc(1, n); }
void mk_free(void *p, size_t n) { mayBlock(); if (p) memory -= n; free(p); }
int mk_memcmp(const void *a, const void *b, size_t n) { return memcmp(a, b, n); }
void mk_log(const char *f, ...) { mayBlock(); logs++; }
uint64_t mk_now_ns(void)
{
    if (!threads) return now;
    timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1000000000ull + t.tv_nsec;
}
}
// one timer; with threads, two of them run it, as thread calls may
struct mk_timer { mk_thread_fn *fn; void *arg; std::mutex m; std::condition_variable cv; uint64_t at; bool stop; int running; std::thread t[2]; };
static mk_timer *timer;
static void timerThread(mk_timer *t)
{
    std::unique_lock<std::mutex> l(t->m);
    while (!t->stop) {
        const uint64_t n = mk_now_ns();
        if (t->at == ~0ull) { t->cv.wait(l); continue; }
        if (t->at > n) { t->cv.wait_for(l, std::chrono::nanoseconds(t->at - n)); continue; }
        t->at = ~0ull; t->running++;
        l.unlock(); t->fn(t->arg); l.lock();
        t->running--; t->cv.notify_all();
    }
}
extern "C" {
mk_timer *mk_timer_alloc(mk_thread_fn *fn, void *arg)
{
    timer = new mk_timer; timer->fn = fn; timer->arg = arg; timer->at = ~0ull; timer->stop = false; timer->running = 0;
    if (threads) for (auto &x : timer->t) x = std::thread(timerThread, timer);
    return timer;
}
void mk_timer_arm(mk_timer *t, uint64_t us) { std::lock_guard<std::mutex> l(t->m); t->at = mk_now_ns() + us * 1000; t->cv.notify_all(); }
void mk_timer_cancel_wait(mk_timer *t)
{
    std::unique_lock<std::mutex> l(t->m); t->at = ~0ull;
    while (t->running) t->cv.wait(l);
}
void mk_timer_free(mk_timer *t)
{
    { std::lock_guard<std::mutex> l(t->m); t->stop = true; t->cv.notify_all(); }
    if (threads) for (auto &x : t->t) x.join();
    delete t; timer = nullptr;
}
}

// ---- the card ----
enum { W = 1920, H = 1080 };
static const uint64_t FRAME = 6944444, MS = 1000000;
static uint32_t regs[0x1000 / 4], vram[CUR_SLOTS][CUR_DIM * CUR_DIM], scan[CUR_DIM * CUR_DIM];
static int armed = -1, scanned = -1, refuse, shows, removed;
static uint32_t pos, nextPos;                   // as the registers have them
static uint64_t frameAt = 1000000000, showTakes = 200000;
static bool haveNext;
static int torn, frames, lostCalls, statCalls;
enum { UNTOUCHED = 0x5eed };

static void positions()                         // what was written since: Update takes the point
{
    if (regs[0x200 / 4] == UNTOUCHED) return;
    regs[0x200 / 4] = UNTOUCHED; nextPos = regs[0x208 / 4]; haveNext = true;
}
static void sameScan() { if (scanned >= 0 && memcmp(scan, vram[scanned], sizeof(scan))) torn++; }
static void frame()
{
    positions();
    sameScan();
    if (armed != scanned) { scanned = armed; if (scanned >= 0) memcpy(scan, vram[scanned], sizeof(scan)); }
    if (haveNext) { pos = nextPos; haveNext = false; }
    frames++;
}
static void (*each)();                          // looks at every frame
static void pass(uint64_t ns)                   // time goes on: frames and the timer, in their order
{
    const uint64_t end = now + ns;
    for (;;) {
        positions();
        uint64_t t = timer && timer->at < frameAt ? timer->at : frameAt;
        if (t > end) break;
        if (t > now) now = t;
        if (timer && timer->at == t && timer->at != frameAt) { timer->at = ~0ull; timer->fn(timer->arg); }
        else { frame(); frameAt += FRAME; if (each) each(); }
    }
    if (now < end) now = end;
}
extern "C" int nvc_cursor_show(int slot)
{
    mayBlock(); shows++;
    if (slot < 0) { removed++; armed = -1; return 0; }
    if (refuse) { refuse--; return -1; }
    if (threads) std::this_thread::sleep_for(std::chrono::microseconds(100));
    else {                                      // frames may pass meanwhile
        const uint64_t end = now + showTakes;
        while (frameAt <= end) { now = frameAt; frame(); frameAt += FRAME; if (each) each(); }
        now = end;
    }
    sameScan();
    armed = slot;
    return 0;
}

// ---- the tests ----
static HwCursor *c;
static uint32_t colour;
static int sx() { return (int16_t)(pos & 0xffff); }
static int sy() { return (int16_t)(pos >> 16); }
static void lost(void *) { mayBlock(); lostCalls++; }
static void stats(void *, const CursorStats *) { mayBlock(); statCalls++; }
static bool picture(uint32_t col, uint32_t w, uint32_t h)
{
    uint32_t *p = cur_buffer(c);
    for (uint32_t i = 0; i < w * h && i < CUR_DIM * CUR_DIM; i++) p[i] = col ^ i;
    return cur_picture(c, w, h);
}
static bool shows_(uint32_t col, uint32_t w, uint32_t h)    // all of the plane: the picture, and nothing around it
{
    if (scanned < 0) return false;
    for (uint32_t y = 0; y < CUR_DIM; y++)
        for (uint32_t x = 0; x < CUR_DIM; x++)
            if (scan[y * CUR_DIM + x] != (x < w && y < h ? col ^ (y * w + x) : 0)) return false;
    return true;
}
static void begin()
{
    memset(regs, 0, sizeof(regs)); memset(vram, 0, sizeof(vram)); memset(scan, 0, sizeof(scan));
    regs[2] = 4; regs[0x200 / 4] = UNTOUCHED;
    armed = scanned = 0; refuse = shows = removed = lostCalls = 0; haveNext = false; each = nullptr;
    pos = nextPos = (uint16_t)-W | (uint32_t)(uint16_t)-H << 16;
    nvc_cursor_hw hw; hw.pio = regs; hw.dim = CUR_DIM;
    for (int i = 0; i < CUR_SLOTS; i++) hw.slot[i] = vram[i];
    c = cur_create(&hw, W, H, 144000, lost, stats, nullptr);
}
static void end() { cur_destroy(c); c = nullptr; }

static int missing, wrongPair;
static void pointerIsThere()
{
    const bool on = scanned >= 0 && scan[0] && sx() > -CUR_DIM && sx() < W && sy() > -CUR_DIM && sy() < H;
    if (!on) missing++;
}
static void pairIsRight()                       // picture 0x11.. belongs to x 100, picture 0x22.. to x 200
{
    if ((scan[0] >> 24) == 0x11 && sx() != 100) wrongPair++;
    if ((scan[0] >> 24) == 0x22 && sx() != 200) wrongPair++;
}

int main()
{
    begin();
    check(cur_works(c), "it works at the start");
    check(picture(0xff102030, 24, 32), "a picture is taken");
    check(cur_state(c, 500, 400, true), "a position is taken");
    pass(3 * FRAME);
    check(shows_(0xff102030, 24, 32), "the picture is on the plane, zeros around it");
    check(sx() == 500 && sy() == 400, "the position");
    // moves: at once, one write each, whatever else goes on
    for (int i = 0; i < 100; i++) { cur_state(c, 500 + i, 400 - i, true); positions(); check(nextPos == ((uint32_t)(500 + i) | (uint32_t)(400 - i) << 16), "a move is written before the call returns"); }
    check(shows == 1, "moves do not go through the modesetting core");
    // edges: the hot spot is inside, the picture hangs over
    static const int edge[][2] = { {-10, -10}, {W - 1, H - 1}, {-23, 5}, {W, 0}, {-CUR_DIM, -CUR_DIM} };
    for (auto &e : edge) { cur_state(c, e[0], e[1], true); pass(FRAME); check(sx() == e[0] && sy() == e[1], "an edge"); }
    cur_state(c, -100000, 100000, true); pass(FRAME);
    check(sx() == -CUR_DIM && sy() == H, "a position far outside does not wrap into the screen");
    // hiding
    cur_state(c, 300, 300, true); pass(FRAME);
    cur_state(c, 300, 300, false); pass(10 * MS);
    check(sx() == 300, "a hide counts only after a while");
    pass(30 * MS);
    check(sx() == -W && sy() == -H, "hidden: outside the screen");
    cur_state(c, 310, 300, true); pass(FRAME);
    check(sx() == 310, "shown again");
    // hide, new picture, show at once: there is a pointer in every frame, and never the new position with the old picture
    picture(0x11000001, 20, 20); cur_state(c, 100, 100, true); pass(10 * FRAME);
    showTakes = 3 * MS;
    for (int i = 0; i < 60; i++) {
        const bool one = i & 1;
        missing = 0;
        cur_state(c, one ? 100 : 200, 100, false);
        picture(one ? 0x11000001 : 0x22000001, 20, 20);
        cur_state(c, one ? 100 : 200, 100, true);
        each = [] { pointerIsThere(); pairIsRight(); };
        pass(40 * MS + i * 111111);
        each = nullptr;
        check(!missing, "no frame without a pointer while the picture changes");
    }
    showTakes = 200000;
    check(!wrongPair, "picture and position change in the same frame");
    // sizes: the shake pointer and back, thin ones, too large
    static const uint32_t size[][2] = { {256, 256}, {32, 32}, {1, 1}, {16, 256}, {256, 8}, {128, 128}, {64, 64}, {2, 2} };
    for (auto &z : size) { picture(0xff000000 + z[0], z[0], z[1]); pass(30 * MS); check(shows_(0xff000000 + z[0], z[0], z[1]), "a size, nothing left of the one before"); }
    check(!cur_picture(c, 257, 10) && !cur_picture(c, 10, 257) && !cur_picture(c, 0, 5), "no picture larger than the plane");
    check(shows_(0xff000002, 2, 2), "the last picture stays");
    // the same picture again: nothing to do
    { const int n = shows; picture(0xff000002, 2, 2); pass(30 * MS); check(shows == n && shows_(0xff000002, 2, 2), "the same picture again costs no update"); }
    // straight alpha in, premultiplied on the plane: every pair of alpha and colour
    {
        uint32_t *p = cur_buffer(c); int off = 0;
        for (uint32_t i = 0; i < 65536; i++) p[i] = i >> 8 << 24 | (i & 255) << 16 | (255 - (i & 255)) << 8 | (i & 255);
        cur_picture(c, 256, 256); pass(30 * MS);
        for (uint32_t i = 0; i < 65536; i++) {
            const uint32_t a = i >> 8, v = i & 255, x = (v * a * 2 + 255) / 510, y = ((255 - v) * a * 2 + 255) / 510;
            off += scan[i] != (a << 24 | x << 16 | y << 8 | x);
        }
        check(!off, "premultiplied, rounded to the nearest");
    }
    // a storm of pictures and moves
    for (int i = 0; i < 2000; i++) { picture(0xff000000 + (uint32_t)i * 7, 1 + i % 256, 1 + i * 3 % 256); cur_state(c, i % W, i % H, true); pass(100000 + i * 997 % 900000); }
    pass(100 * MS);
    check(shows_(0xff000000 + 1999u * 7, 1 + 1999 % 256, 1 + 1999 * 3 % 256) && sx() == 1999 % W && sy() == 1999 % H, "after the storm: the last picture and position");
    check(statCalls > 0, "the numbers are reported");
    // no room in the channel for a while
    regs[2] = 0; cur_state(c, 700, 700, true); pass(5 * MS);
    check(sx() != 700, "no room: not written");
    regs[2] = 1; pass(15 * MS);
    check(sx() == 700 && sy() == 700 && cur_works(c), "room again: the position comes by itself");
    // refused twice, then taken
    refuse = 2; picture(0xff999999, 30, 30); cur_state(c, 710, 700, true); pass(60 * MS);
    check(sx() == 710, "a refused picture does not hold the pointer");
    pass(300 * MS);
    check(shows_(0xff999999, 30, 30) && !lostCalls, "taken at a later try");
    // refused for good
    refuse = 1000; picture(0xff888888, 30, 30); pass(300 * MS);
    check(!lostCalls && shows_(0xff999999, 30, 30), "until then the last picture stays");
    pass(1000 * MS);
    check(lostCalls == 1 && !cur_works(c), "refused for good: given up, told once");
    check(removed == 1 && scanned == -1 && sx() == -W, "and the plane is empty: never two pointers");
    check(!cur_state(c, 1, 1, true) && !picture(1, 1, 1), "no calls taken any more");
    pass(3000 * MS);
    check(lostCalls == 1, "still told once");
    end();

    begin();                                    // the channel stops for good
    picture(0xff777777, 10, 10); cur_state(c, 10, 10, true); pass(20 * MS);
    regs[2] = 0; for (int i = 0; i < 100; i++) { cur_state(c, i, i, true); pass(5 * MS); }
    check(cur_works(c), "half a second without room is not the end");
    for (int i = 0; i < 200; i++) { cur_state(c, i, i, true); pass(5 * MS); }
    check(lostCalls == 1 && !cur_works(c) && removed == 1, "a second without room is");
    end();

    begin(); picture(0xff000001, 5, 5); refuse = 1000; picture(0xff000002, 5, 5); end();    // destroyed with work to do
    check(!torn, "nothing written into what the head reads");

    threads = true;                             // one caller, two timer threads: nothing gets lost
    for (int round = 0; round < 30; round++) {
        begin();
        for (int i = 0; i < 400; i++) {
            picture(0xff000000 + (uint32_t)i, 1 + i % 40, 1 + i % 50);
            cur_state(c, i, i, i % 7 != 0);
            if (i % 50 == 0) std::this_thread::sleep_for(std::chrono::microseconds(500));
        }
        // the last word is a position, or a picture that comes while the timer's thread has another in hand
        cur_state(c, 900 + round, 901, true);
        if (round & 1) for (int i = 0; i < 3; i++) { std::this_thread::sleep_for(std::chrono::microseconds(60 + round * 7)); picture(0xff000000 + 397 + i, 9, 9); }
        std::this_thread::sleep_for(std::chrono::milliseconds(120));
        colour = 0xff000000 + 399;
        mk_timer_cancel_wait(timer);
        check(armed >= 0 && vram[armed][0] == colour, "threads: the last picture");
        check(regs[0x208 / 4] == ((uint32_t)(900 + round) | 901u << 16), "threads: the last position");
        end();
    }
    check(!underLock, "nothing that may sleep with the lock held");
    check(!memory, "all memory given back");
    printf("hardware cursor: %d checks, %s\n", checks, bad ? "FAILED" : "ok");
    return bad != 0;
}
