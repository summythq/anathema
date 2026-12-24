// scanpipe.cpp: copies the accelerator's frames onto the lit surface (scanpipe.h), on a thread of its own.
//
// The accelerator hands a frame over inside the family's transaction handling, where nothing may wait. The frame's
// content may still be on its way from the GPU: the surface fence registry (surffence.h) knows which writes are to be
// waited for, so the waiting and the copy happen here. The copy is the processor's, through BAR1 (write-combined),
// or the card's (cardcopy.cpp), which is what happens unless nvc_pipecopy=0 is on the boot line.
//
// WindowServer's Metal layer hands a frame over as soon as its drawing was given to the card and marks the surface until that is done
// (AGPU_TWIN_BUSY / IDLE, AnaBusyMarks.h); the frame waits here. Without marks WindowServer itself waited for the card, twice a frame,
// and began the next one only then. nvc_pipehold=0 refuses the marks, which brings that back, to compare.
// SPDX-License-Identifier: MIT
#include <IOKit/IOLib.h>
#include <IOKit/IOLocks.h>
#include <IOKit/IOMemoryDescriptor.h>
#include <IOKit/IOService.h>
#include <kern/clock.h>
#include "../mk.h"
#include "../accel.h"
#include "scanpipe.h"
#include "scanq.h"
#include "scantimes.h"
#include "../../../AnathemaFB/AnaBusyMarks.h"
#include "cardcopy.h"
#include "surffence.h"

// At 60 Hz three frames. A writer that has not finished by then is not waited for again for a while (sfr_penalize), so
// one that never signals cannot stop the desktop.
static_assert(SCAN_STAGES == 5, "stageName, gapLine");
static const uint64_t kFenceWaitNs = 50000000ULL, kSayNs = 10000000000ULL;
// As AnathemaGPU.h says. After kHoldNs the frame is shown as it is, and again when its drawing is done. A mark older than kMarkNs has lost its end.
static const uint64_t kHoldNs = 100000000ULL, kMarkNs = 1000000000ULL;
volatile uint64_t nvc_blank_at;                         // vblank.cpp: the last blank there was

struct ScanFrame {
    AnaScanoutFrame f;                                  // f.surface is retained
    SfrSnapshot fence;
    uint64_t mark;                                      // the newest drawing it waits for; 0: none
    ScanTimes t;
};

struct ScanPipe {
    IOLock *lock;
    uint8_t *va;
    uint32_t w, h, pitch;
    ScanQ<ScanFrame> q;
    ScanFrame cur;                                      // the copy thread's
    AnaScanoutEventFn *fn;
    void *arg;
    uint32_t calling;                                   // event calls under way
    bool quit, ended;
    // since the last summary in the log
    uint64_t saidAt, copied, dropped, waited, gaveUp, copyNs, copyMaxNs, waitNs;
    // mapNs: the part of the copy that maps the surface's pages. restNs: from a finished frame to the next one handed over,
    // i.e. WindowServer's own work, its drawing on the card and the wait for the vertical blank
    uint64_t mapNs, restNs, rests, finishedAt;
    uint64_t refused, late;
    CardCopy *card;                                     // the copy thread's; nvc_pipecopy=1
    bool cardAsked;
    uint64_t second;                    // offset of the second lit surface; 0: there is none
    bool atSecond, flipping;            // which is shown; pictures are made in the other one
    bool home;                          // under the lock: what is drawn now goes into the first surface, so show that one
    bool unsure;                        // a flip was asked for and never reported: either may be shown, so both get every picture
    uint64_t flips, blankNs, blankMaxNs;
    uint64_t byCard, byTwin, kept;      // kept: frames not shown because their pages were stale
    struct { uint32_t sid; uint64_t at; } shown[8];     // the surfaces shown last
    // for whoever watches from outside (tools/desktop): properties of the framebuffer
    OSNumber *nFrames, *nPicture, *nBlack;              // frames shown; looks at the screen's memory that found a picture, or only black
    uint64_t frames, looked[2], lookedAt;
    AnaBusyMarks marks;                                 // the drawings under way
    bool noMarks;
    ScanFrame again;                                    // shown before its drawing was done: once more when it is
    bool forCard;                                       // or shown while a late copy of the card's was outstanding, which can land on it: once more after that
    uint64_t held, heldNs, heldMaxNs, heldOut;          // since the last summary
    uint64_t drawMaxNs, endless, endedLate;             // the longest drawing under a second; those over it, and how many ended after all
    struct { uint32_t sid; ScanTimes t; } drawing[8];   // what is known of the next picture of a surface
    ScanGaps gaps, asked;                               // since the last summary; since somebody asked (scan_measure)
    bool measuring;
    uint64_t period;
};

// Calls about twins come from the GPU's connections, which know nothing of the framebuffer's life: they hold pipeLock from
// looking at these two to the end, and scan_destroy takes thePipe away under it. Made once and kept.
static IOLock *pipeLock;
static bool pipeLockMade(void)
{
    if (pipeLock) return true;
    IOLock *l = IOLockAlloc();
    if (l && !__sync_bool_compare_and_swap(&pipeLock, (IOLock *)nullptr, l)) IOLockFree(l);
    return pipeLock != nullptr;
}
static ScanPipe *thePipe;                               // one display
static task_t theServer;                                // referenced: no later task has its address

static void drop(ScanFrame *f)
{
    sfr_release(&f->fence);
    OSSafeReleaseNULL(f->f.surface);
}

// Tells the accelerator. Not under the lock: it may ask done() at once.
static void tell(ScanPipe *p, uint64_t seq)
{
    IOLockLock(p->lock);
    AnaScanoutEventFn *fn = p->fn;
    void *arg = p->arg;
    if (fn) p->calling++;
    IOLockUnlock(p->lock);
    if (!fn) return;
    fn(arg, kAnaScanoutEventFrameDone, seq);
    IOLockLock(p->lock);
    if (!--p->calling) IOLockWakeup(p->lock, &p->calling, false);
    IOLockUnlock(p->lock);
}

static void noFlips(ScanPipe *p, const char *why)
{
    mk_log("display pipe: flip %s: from here the pictures go into the surface that is shown", why);
    p->flipping = false;
}

// Waits until the last flip has happened: only then is the other surface free. false: no more flips.
static bool blank(ScanPipe *p, uint64_t *took)
{
    const uint64_t t0 = mk_now_ns();
    int pending;
    while ((pending = nvc_display_flip_pending()) == 1 && mk_now_ns() - t0 < 100000000ULL) IOSleep(1);
    const uint64_t t = *took = mk_now_ns() - t0;
    p->blankNs += t;
    if (t > p->blankMaxNs) p->blankMaxNs = t;
    if (pending) {
        p->unsure = true;
        noFlips(p, pending == 1 ? "did not happen in 100 ms" : "state unknown");
    }
    return !pending;
}

// The accelerator let go of the display, or copies a frame itself: from here on everything is drawn into the first surface, which console and
// framebuffer have. While the second one is shown nobody would see it. The copy thread, under the lock, which it gives up meanwhile.
static void goHome(ScanPipe *p)
{
    p->home = false;
    if (!p->atSecond && !p->unsure) return;
    IOLockUnlock(p->lock);
    bool there = false;
    for (int i = 0; i < 3 && !there; i++) {
        uint64_t took;
        if (p->flipping) blank(p, &took);
        if (!(there = nvc_display_flip(0) == 0)) { IOSleep(20); continue; }
        p->atSecond = false;
        for (int k = 0; k < 100 && (p->unsure = nvc_display_flip_pending() != 0); k++) IOSleep(1);
    }
    mk_log("display pipe: %s", there ? "nobody hands over pictures: the first surface is shown again" : "the first surface could not be shown again");
    IOLockLock(p->lock);
}

// Is there a picture in the surface that is shown? 64 pixels, read back through BAR1: what the display engine reads, whoever wrote it.
static bool picture(const ScanPipe *p)
{
    const uint8_t *va = p->va + (p->atSecond ? p->second : 0);
    for (uint32_t y = 0; y < 8; y++)
        for (uint32_t x = 0; x < 8; x++)
            if (*(const volatile uint32_t *)(va + (uint64_t)(p->h * (2 * y + 1) / 16) * p->pitch + (p->w * (2 * x + 1) / 16) * 4) & 0xffffff) return true;
    return false;
}

static void count(ScanPipe *p, uint64_t now)            // the copy thread, after a frame
{
    p->frames++;
    if (p->nFrames) p->nFrames->setValue(p->frames);
    if (p->lookedAt && now - p->lookedAt < 1000000000ULL) return;
    p->lookedAt = now;
    const bool is = picture(p);
    if (OSNumber *n = is ? p->nPicture : p->nBlack) n->setValue(++p->looked[is]);
}

// What does not fit is cut, what the frame does not cover is black.
// The surface is mapped a window at a time: its pages are mapped by WindowServer already, and every further mapping of a
// page takes an entry from a small reserve of the kernel (nvos/nv.c, nv_alloc_pages). A whole 2560x1440 frame would take
// 3600 of the about 4000 a machine with 4 GB has; a window takes 257 at most and gives them back.
static bool copy(ScanPipe *p, const AnaScanoutFrame &f, uint64_t to)
{
    const uint64_t size = f.md->getLength(), max = 1024 * 1024;
    const uint32_t px = f.w < p->w ? f.w : p->w;
    uint32_t rows = f.mdOffset < size ? scan_rows(px, f.h, f.stride, size - f.mdOffset) : 0;
    if (rows > p->h) rows = p->h;
    if (!rows) return false;
    const bool ten = scan_ten(f.format);
    for (uint32_t y = 0; y < rows;) {
        uint64_t start, len;
        const uint64_t off = f.mdOffset + (uint64_t)y * f.stride;
        const uint32_t n = scan_window(off, px, f.stride, rows - y, max, &start, &len);
        const uint64_t t0 = mk_now_ns();
        IOMemoryMap *map = f.md->createMappingInTask(kernel_task, 0, kIOMapAnywhere | kIOMapReadOnly | kIOMapUnique, start, len);
        if (!map) return false;
        const uint64_t t1 = mk_now_ns();
        const uint8_t *src = (const uint8_t *)map->getVirtualAddress() + (off - start);
        for (uint32_t k = 0; k < n; k++, y++) {
            uint8_t *out = p->va + to + (size_t)y * p->pitch;
            scan_line((uint32_t *)out, (const uint32_t *)(src + (size_t)k * f.stride), px, ten);
            if (px < p->w) bzero(out + (size_t)px * 4, (size_t)(p->w - px) * 4);
        }
        const uint64_t t2 = mk_now_ns();
        map->release();
        p->mapNs += t1 - t0 + (mk_now_ns() - t2);
    }
    for (uint32_t y = rows; y < p->h; y++) bzero(p->va + to + (size_t)y * p->pitch, (size_t)p->w * 4);
    __asm__ volatile("sfence" ::: "memory");
    return true;
}

static const char *const stageName[SCAN_STAGES] = { "before drawing", "drawing until handed over", "waiting for the drawing", "waiting for the flip", "copying" };

// One line about gaps, under the lock: 0 the summary, then the longest ones. false: there is no such line.
static bool gapLine(const ScanGaps &g, uint32_t line, char *b, size_t size)
{
    if (!line) {
        const uint64_t n = g.n ? g.n : 1;
        snprintf(b, size, "%llu gaps, %llu us each: %s %llu, %s %llu, %s %llu, %s %llu, %s %llu; the card drew %llu us (%llu known); refreshes apart 0:%llu 1:%llu 2:%llu 3:%llu 4:%llu 5:%llu 6:%llu 7+:%llu; "
                 "%llu pauses, longest %llu ms", g.n, g.total / n / 1000, stageName[0], g.sum[0] / n / 1000, stageName[1], g.sum[1] / n / 1000, stageName[2], g.sum[2] / n / 1000,
                 stageName[3], g.sum[3] / n / 1000, stageName[4], g.sum[4] / n / 1000, g.cards ? g.card / g.cards / 1000 : 0, g.cards, g.bin[0], g.bin[1], g.bin[2], g.bin[3], g.bin[4],
                 g.bin[5], g.bin[6], g.bin[7], g.pauses, g.pauseMax / 1000000);
        return true;
    }
    if (line > g.kept) return false;
    const ScanGap &w = g.worst[line - 1];
    uint32_t most = 0;
    for (uint32_t i = 1; i < SCAN_STAGES; i++) if (w.stage[i] > w.stage[most]) most = i;
    snprintf(b, size, "%llu us at %llu ms, most of it %s: %llu + %llu + %llu + %llu + %llu; the card drew %llu us; begun %llu us after a blank", w.gap / 1000, (w.at - g.since) / 1000000,
             stageName[most], w.stage[0] / 1000, w.stage[1] / 1000, w.stage[2] / 1000, w.stage[3] / 1000, w.stage[4] / 1000, w.card / 1000, w.blank / 1000);
    return true;
}

static void say(ScanPipe *p, uint64_t now)              // under the lock
{
    if (!p->copied || now - p->saidAt < kSayNs) return;
    mk_log("display pipe: %llu frames in %llu ms, copy %llu us (worst %llu), %llu waited for the GPU (%llu us each), "
           "%llu not waited for any longer, %llu replaced by a newer one; mapping %llu us of the copy, %llu us from a shown "
           "frame to the next (%llu); %llu by the card, %llu of them from video memory", p->copied, (now - p->saidAt) / 1000000,
           p->copyNs / p->copied / 1000, p->copyMaxNs / 1000, p->waited, p->waited ? p->waitNs / p->waited / 1000 : 0,
           p->gaveUp, p->dropped, p->mapNs / p->copied / 1000, p->rests ? p->restNs / p->rests / 1000 : 0, p->rests, p->byCard, p->byTwin);
    if (p->flips) mk_log("display pipe: %llu flips, waited %llu us each for the one before (worst %llu)", p->flips, p->blankNs / p->flips / 1000, p->blankMaxNs / 1000);
    if (p->held) mk_log("display pipe: %llu held for the card's drawing, %llu us each, worst %llu, %llu given up; the longest drawing %llu us, %llu over a second (%llu of such ended)", p->held,
                        p->heldNs / p->held / 1000, p->heldMaxNs / 1000, p->heldOut, p->drawMaxNs / 1000, p->endless, p->endedLate);
    if (p->gaps.n) {
        char b[512];
        for (uint32_t i = 0; i < 4 && gapLine(p->gaps, i, b, sizeof(b)); i++) mk_log("display pipe: %s%s", i ? "long gap: " : "", b);
    }
    p->gaps.begin(p->period, now);
    p->held = p->heldNs = p->heldMaxNs = p->heldOut = p->drawMaxNs = p->endless = p->endedLate = 0;
    p->flips = p->blankNs = p->blankMaxNs = 0;
    p->mapNs = p->restNs = p->rests = p->byCard = p->byTwin = 0;
    p->copied = p->dropped = p->waited = p->gaveUp = p->copyNs = p->copyMaxNs = p->waitNs = 0;
    p->saidAt = now;
}

static void sleepUntil(ScanPipe *p, uint64_t now, uint64_t until)      // or until something changes. Under the lock
{
    uint64_t d;
    clock_interval_to_deadline((uint32_t)(until - now), 1, &d);       // both at most kHoldNs apart
    IOLockSleepDeadline(p->lock, &p->q, d, THREAD_UNINT);
}

static bool drawing(ScanPipe *p, const ScanFrame &f, uint64_t now)
{
    uint64_t mark = f.mark;
    return mark && p->marks.busy(f.f.sid, &mark, now, kMarkNs);
}

// Waits until what was drawn into the frame's surface before it was handed over is done. Under the lock. false: it took too long.
static bool hold(ScanPipe *p, ScanFrame *f)
{
    const uint64_t t0 = mk_now_ns();
    uint64_t now = t0;
    bool out = false;
    while (drawing(p, *f, now) && !out) {
        if (now - t0 >= kHoldNs || p->quit) out = true;
        else { sleepUntil(p, now, t0 + kHoldNs); now = mk_now_ns(); }
    }
    if (now != t0) {
        p->held++; p->heldNs += now - t0; p->heldOut += out;
        if (now - t0 > p->heldMaxNs) p->heldMaxNs = now - t0;
    }
    for (auto &d : p->drawing) if (d.sid == f->f.sid && f->t.begun && d.t.drawn > f->t.drawn) f->t.drawn = d.t.drawn;
    return !out;
}

static void worker(void *ctx)
{
    ScanPipe *p = (ScanPipe *)ctx;
    IOLockLock(p->lock);
    while (!p->quit) {
        const bool redo = !p->q.take(&p->cur) && p->again.f.surface;
        if (redo) {                                     // nothing newer came: the picture whose drawing was late
            const uint64_t now = mk_now_ns();
            if (drawing(p, p->again, now)) { sleepUntil(p, now, now + 100000000ULL); continue; }
            if (p->forCard && card_copy_waits(p->card)) { sleepUntil(p, now, now + 20000000ULL); continue; }
            p->cur = p->again;
        } else if (!p->q.copying) {
            if (p->home) goHome(p);
            else IOLockSleep(p->lock, &p->q, THREAD_UNINT);
            continue;
        }
        ScanFrame &c = p->cur;
        if (!redo) OSSafeReleaseNULL(p->again.f.surface);
        p->again = {};
        p->forCard = false;
        if (!hold(p, &c)) { p->again = c; p->again.fence = {}; p->again.f.surface->retain(); }
        IOLockUnlock(p->lock);
        const uint64_t t0 = mk_now_ns();
        const bool wait = c.fence.n != 0;
        bool gaveUp = false;
        if (wait && sfr_wait(&c.fence, kFenceWaitNs) != kIOReturnSuccess) {
            sfr_penalize(&c.fence, mk_now_ns());
            gaveUp = true;
        }
        const uint64_t t1 = mk_now_ns();
        if (!p->cardAsked) {
            p->cardAsked = true;
            if (mk_boot_arg("nvc_pipecopy", 1)) {
                CardCopy *cc = card_copy_create(p->w, p->h, p->pitch);
                p->second = cc ? nvc_display_second() : 0;
                p->flipping = p->second != 0;
                if (p->flipping) mk_log("display pipe: pictures are made in the surface that is not shown");
                IOLockLock(p->lock);
                p->card = cc;
                IOLockUnlock(p->lock);
            }
        }
        card_copy_prepare(p->card);
        bool twin = false;
        uint64_t blanked = 0;
        bool card = p->card && c.f.w >= p->w && c.f.h >= p->h && !scan_ten(c.f.format) && !card_copy_dead(p->card);
        if (card) {
            const bool hidden = p->flipping && blank(p, &blanked);
            card = card_copy(p->card, c.f.sid, c.f.md, c.f.mdOffset, c.f.stride, hidden != p->atSecond ? p->second : 0, &twin);
            if (card && p->unsure) card = card_copy(p->card, c.f.sid, c.f.md, c.f.mdOffset, c.f.stride, p->atSecond ? 0 : p->second, &twin);
            if (card && hidden) {
                if (nvc_display_flip(!p->atSecond) == 0) {
                    p->atSecond = !p->atSecond;
                    p->flips++;
                } else {
                    noFlips(p, "refused");
                    card = card_copy(p->card, c.f.sid, c.f.md, c.f.mdOffset, c.f.stride, p->atSecond ? p->second : 0, &twin);
                }
            }
        }
        const bool stale = !card && p->card && card_twin_stale(p->card, c.f.sid);      // the last picture stays instead
        const uint64_t at = p->atSecond ? p->second : 0;
        const bool ok = card || (!stale && copy(p, c.f, at) && (!p->unsure || copy(p, c.f, p->second - at)));
        const uint64_t t2 = mk_now_ns();
        if (ok) count(p, t2);
        const bool waits = card_copy_waits(p->card);
        nvc_perf_frame();
        IOLockLock(p->lock);
        if (waits && !p->again.f.surface && !p->home) { p->again = c; p->again.fence = {}; p->again.f.surface->retain(); p->forCard = true; }
        IOLockUnlock(p->lock);
        const uint32_t sid = c.f.sid;
        drop(&c);
        IOLockLock(p->lock);
        if (redo) continue;                             // it was counted and reported when it was shown the first time
        const uint64_t seq = p->q.finish();
        c.t.held = t1; c.t.free = t1 + blanked; c.t.done = t2;
        p->gaps.add(c.t);
        if (p->measuring) p->asked.add(c.t);
        p->finishedAt = t2;
        static bool first, bad;
        const bool sayFirst = ok && !first, sayBad = !ok && !stale && !bad, sayKept = stale && !p->kept;
        if (ok) {
            first = true;
            p->copied++;
            p->byCard += card;
            p->byTwin += card && twin;
            const uint64_t took = t2 - t1 - blanked;
            p->copyNs += took;
            if (took > p->copyMaxNs) p->copyMaxNs = took;
        } else if (stale) {
            p->kept++;
        } else {
            bad = true;
        }
        if (wait) { p->waited++; p->waitNs += t1 - t0; }
        p->gaveUp += gaveUp;
        say(p, t2);
        IOLockUnlock(p->lock);
        if (sayFirst) mk_console("nvclean: the first frame of the display pipe is on the screen (%llu us)", (t2 - t1) / 1000);
        if (sayBad) mk_log("display pipe: frame %llu could not be read: not shown", seq);
        if (sayKept) mk_log("display pipe: surface %u's pages are older than its picture: the last one stays on the screen", sid);
        tell(p, seq);
        IOLockLock(p->lock);
    }
    OSSafeReleaseNULL(p->again.f.surface);
    goHome(p);
    p->ended = true;
    IOLockWakeup(p->lock, &p->ended, false);
    IOLockUnlock(p->lock);
}

static void numbersGone(ScanPipe *p)                    // the framebuffer keeps its own references
{
    OSSafeReleaseNULL(p->nFrames);
    OSSafeReleaseNULL(p->nPicture);
    OSSafeReleaseNULL(p->nBlack);
}

ScanPipe *scan_create(IOService *owner, void *va, uint32_t width, uint32_t height, uint32_t pitch, uint32_t refreshMilliHz)
{
    if (!va || !width || !height || pitch < (uint64_t)width * 4) return nullptr;
    ScanPipe *p = (ScanPipe *)IOMallocZero(sizeof(ScanPipe));
    if (!p) return nullptr;
    p->va = (uint8_t *)va;
    p->w = width;
    p->h = height;
    p->pitch = pitch;
    p->saidAt = mk_now_ns();
    p->noMarks = !mk_boot_arg("nvc_pipehold", 1);
    p->period = 1000000000000ULL / (refreshMilliHz < 10000 ? 60000 : refreshMilliHz);
    p->gaps.begin(p->period, p->saidAt);
    struct { const char *name; OSNumber **n; } seen[] = {
        { "NVCleanPipeFrames", &p->nFrames }, { "NVCleanPipePicture", &p->nPicture }, { "NVCleanPipeBlack", &p->nBlack },
    };
    for (auto &k : seen)
        if (owner && (*k.n = OSNumber::withNumber(0ULL, 64))) owner->setProperty(k.name, *k.n);
    p->lock = IOLockAlloc();
    if (p->lock && pipeLockMade() && mk_thread_start(worker, p) == 0) {
        IOLockLock(pipeLock);
        thePipe = p;
        IOLockUnlock(pipeLock);
        return p;
    }
    if (p->lock) IOLockFree(p->lock);
    numbersGone(p);
    IOFree(p, sizeof(ScanPipe));
    return nullptr;
}

void scan_destroy(ScanPipe *p)
{
    if (!p) return;
    IOLockLock(pipeLock);
    thePipe = nullptr;
    IOLockUnlock(pipeLock);
    scan_events(p, nullptr, nullptr);
    scan_release(p);
    IOLockLock(p->lock);
    p->quit = true;
    IOLockWakeup(p->lock, &p->q, false);
    while (!p->ended) IOLockSleep(p->lock, &p->ended, THREAD_UNINT);
    IOLockUnlock(p->lock);
    scan_release(p);                                    // one that came in between
    card_copy_destroy(p->card);
    numbersGone(p);
    IOLockFree(p->lock);
    IOFree(p, sizeof(ScanPipe));
}

static void lettingGo(ScanPipe *p)                      // under the lock
{
    OSSafeReleaseNULL(p->again.f.surface);
    p->again = {};
    p->home = true;
    IOLockWakeup(p->lock, &p->q, false);
}

IOReturn scan_show(ScanPipe *p, AnaScanoutFrame *f)
{
    if (!p) return kIOReturnUnsupported;
    if (!scan_format(f->format) || f->addressFormat || f->compression || !f->w || !f->h ||
        f->stride < (uint64_t)f->w * 4 || !f->md || !f->surface) {
        IOLockLock(p->lock);
        const bool first = !p->refused++;
        lettingGo(p);
        IOLockUnlock(p->lock);
        if (first) mk_log("display pipe: frame %ux%u, format %08x, layout %u/%u not taken: the accelerator copies it", f->w,
                          f->h, f->format, f->addressFormat, f->compression);
        return kIOReturnUnsupported;
    }
    ScanFrame n = {}, old = {};
    n.f = *f;
    const uint64_t now = mk_now_ns();
    sfr_snapshot(f->sid, 0, now, &n.fence);
    f->surface->retain();
    uint64_t oldSeq;
    IOLockLock(p->lock);
    f->seq = p->q.put(n, now, &old, &oldSeq);
    p->home = false;
    if (oldSeq) p->dropped++;
    uint32_t at = 0;
    for (uint32_t i = 0; i < 8; i++) if (p->shown[i].at < p->shown[at].at) at = i;
    for (uint32_t i = 0; i < 8; i++) if (p->shown[i].sid == f->sid) at = i;
    p->shown[at].sid = f->sid;
    p->shown[at].at = now;
    p->marks.busy(f->sid, &p->q.next.mark, now, kMarkNs);
    ScanTimes &t = p->q.next.t;
    for (auto &d : p->drawing) if (d.sid == f->sid) { t = d.t; d.t = {}; }
    t.shown = now;
    if (p->finishedAt && now - p->finishedAt < 100000000ULL) { p->restNs += now - p->finishedAt; p->rests++; }  // in motion
    p->finishedAt = 0;
    IOLockWakeup(p->lock, &p->q, true);
    IOLockUnlock(p->lock);
    if (oldSeq) drop(&old);
    return kIOReturnSuccess;
}

bool scan_done(ScanPipe *p, uint64_t seq)
{
    if (!p) return true;
    bool late;
    IOLockLock(p->lock);
    const bool done = p->q.done(seq, mk_now_ns(), &late);
    const bool first = late && !p->late++;
    IOLockUnlock(p->lock);
    if (first) mk_log("display pipe: frame %llu not shown after %llu ms: given up", seq, kScanGiveUpNs / 1000000);
    return done;
}

void scan_release(ScanPipe *p)
{
    if (!p) return;
    ScanFrame old = {};
    IOLockLock(p->lock);
    const uint64_t seq = p->q.clear(&old);
    lettingGo(p);
    IOLockUnlock(p->lock);
    if (!seq) return;
    drop(&old);
    tell(p, seq);
}

IOReturn scan_events(ScanPipe *p, AnaScanoutEventFn *fn, void *arg)
{
    if (!p) return kIOReturnNotReady;
    IOLockLock(p->lock);
    p->fn = nullptr;                                    // nobody is called with the old fn and the new arg
    while (p->calling) IOLockSleep(p->lock, &p->calling, THREAD_UNINT);
    p->arg = arg;
    p->fn = fn;
    IOLockUnlock(p->lock);
    return kIOReturnSuccess;
}

// AGPU_TWIN_BUSY and IDLE. Refused: the Metal layer waits for the card before it lets WindowServer go on.
static IOReturn mark(ScanPipe *p, uint32_t sid, uint64_t seq, bool begins)
{
    const uint64_t now = mk_now_ns();
    bool ok = true;
    IOLockLock(p->lock);
    uint32_t at = 0;                                    // the surface's place, or the one used longest ago
    for (uint32_t i = 0; i < 8; i++) if (p->drawing[i].t.begun < p->drawing[at].t.begun) at = i;
    for (uint32_t i = 0; i < 8; i++) if (p->drawing[i].sid == sid) at = i;
    auto &d = p->drawing[at];
    bool known = begins;
    for (auto &e : p->marks.m) {                        // a frame that was given up: was the card slow, or was the end lost?
        if (!e.sid) continue;
        const uint64_t age = now - e.at;
        if (age >= kMarkNs) { p->endless++; e = {}; }
        else if (!begins && e.sid == sid && e.seq == seq) { known = true; if (age > p->drawMaxNs) p->drawMaxNs = age; }
    }
    p->endedLate += !known;
    if (begins) {
        if (d.sid != sid) { d.sid = sid; d.t = {}; }
        if (!d.t.begun) { d.t = {}; d.t.begun = now; d.t.blank = nvc_blank_at; }
        ok = !p->noMarks && p->marks.add(sid, seq, now, kMarkNs);
    } else {
        if (d.sid == sid) d.t.drawn = now;
        p->marks.remove(sid, seq);
        IOLockWakeup(p->lock, &p->q, false);
    }
    IOLockUnlock(p->lock);
    return ok ? kIOReturnSuccess : kIOReturnNoResources;
}

// The pipe there is, with pipeLock held; nullptr: none, and nothing is held.
static ScanPipe *pipeNow(void)
{
    if (!pipeLock) return nullptr;
    IOLockLock(pipeLock);
    ScanPipe *p = thePipe;
    if (!p) IOLockUnlock(pipeLock);
    return p;
}

void scan_hold(bool on)
{
    ScanPipe *p = pipeNow();
    if (!p) return;
    IOLockLock(p->lock);
    p->noMarks = !on;
    IOLockUnlock(p->lock);
    IOLockUnlock(pipeLock);
    mk_log("display pipe: %s", on ? "WindowServer goes on while the card draws" : "WindowServer waits for the card (as before interface 1.4)");
}

void scan_queue(bool own)
{
    ScanPipe *p = pipeNow();
    if (!p) return;
    IOLockLock(p->lock);
    CardCopy *card = p->card;
    IOLockUnlock(p->lock);
    card_copy_queue(card, own);
    IOLockUnlock(pipeLock);
    mk_log("display pipe: the copies go %s", own ? "to a copy engine of their own" : "into the graphics engine's queue");
}

void scan_measure(bool on)
{
    ScanPipe *p = pipeNow();
    if (!p) return;
    IOLockLock(p->lock);
    if (on) p->asked.begin(p->period, mk_now_ns());
    p->measuring = on;
    IOLockUnlock(p->lock);
    IOLockUnlock(pipeLock);
}

bool scan_gap_line(uint32_t line, char *b, size_t size)
{
    ScanPipe *p = pipeNow();
    if (!p) return false;
    IOLockLock(p->lock);
    const bool is = gapLine(p->asked, line, b, size);
    IOLockUnlock(p->lock);
    IOLockUnlock(pipeLock);
    return is;
}

void scan_server(const void *server)
{
    task_t task = (task_t)const_cast<void *>(server);
    if (!pipeLockMade()) return;
    task_reference(task);
    IOLockLock(pipeLock);
    task_t old = theServer;
    theServer = task;
    if (ScanPipe *p = thePipe) {
        IOLockLock(p->lock);
        p->marks.reset();                               // the old one's drawings end without a word
        IOLockUnlock(p->lock);
    }
    IOLockUnlock(pipeLock);
    if (old) task_deallocate(old);
}

static IOReturn twinLocked(const void *task, uint32_t sid, uint32_t op, nvc_accel_conn *from, uint64_t va, uint64_t size,
                           uint32_t pitch, uint64_t *state)
{
    ScanPipe *p = thePipe;
    if (!task || task != theServer) return kIOReturnNotPrivileged;
    const bool marks = op == AGPU_TWIN_BUSY || op == AGPU_TWIN_IDLE;
    if (!p) return marks ? kIOReturnNoResources : kIOReturnSuccess;
    if (marks) return mark(p, sid, va, op == AGPU_TWIN_BUSY);
    const uint64_t now = mk_now_ns();
    bool shown = false;
    IOLockLock(p->lock);
    CardCopy *card = p->card;
    for (uint32_t i = 0; i < 8; i++) shown |= p->shown[i].sid == sid && now - p->shown[i].at < 10000000000ULL;
    IOLockUnlock(p->lock);
    if (!card) return kIOReturnSuccess;
    if (op == AGPU_TWIN_CLEAR) card_twin_clear(card, task, sid);
    if (card_copy_dead(card)) return kIOReturnSuccess;
    if (op == AGPU_TWIN_SET) {
        if (!shown) return kIOReturnNotReady;
        if (card_twin_set(card, task, sid, from, va, size, pitch)) return kIOReturnNoResources;
    }
    *state = (shown ? AGPU_TWIN_SHOWN : 0) | (card_twin_is_set(card, sid) ? AGPU_TWIN_IS_SET : 0);
    return kIOReturnSuccess;
}

IOReturn scan_twin(const void *task, uint32_t sid, uint32_t op, nvc_accel_conn *from, uint64_t va, uint64_t size, uint32_t pitch,
                   uint64_t *state)
{
    *state = 0;
    if (!pipeLock) return kIOReturnNotPrivileged;       // no server known either
    IOLockLock(pipeLock);
    const IOReturn rc = twinLocked(task, sid, op, from, va, size, pitch, state);
    IOLockUnlock(pipeLock);
    return rc;
}

void scan_twin_gone(const void *task)
{
    if (!pipeLock) return;
    IOLockLock(pipeLock);
    ScanPipe *p = thePipe;
    CardCopy *card = nullptr;
    if (p && task && task == theServer) {
        IOLockLock(p->lock);
        card = p->card;
        IOLockUnlock(p->lock);
    }
    if (card) card_twin_clear(card, task, 0);
    IOLockUnlock(pipeLock);
}
