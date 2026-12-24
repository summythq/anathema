// g9: the render engine of Intel's 9th generation graphics (Skylake, Kaby, Coffee, Whiskey and Comet Lake), portable core:
// bring-up, GGTT, an address space for each client, submission through execlists, hang detection and reset. No IOKit in here:
// the kext, the simulated chip (tests/g9_sim.h) and a harness on a real chip supply registers, memory and time through G9Ops.
//
// Its shape (operations table, spaces, sequence numbers, one lock held by the caller) follows destinal's hgt for Haswell.
// The chip differs where it matters: each client has a context with 4 levels of page tables of its own that the chip loads
// itself, so there is no directory to swap by hand, and commands of a client run without privilege, checked by the chip.
// Only the render engine is offered: the copy engine of this generation needs its batches checked by software (CVE-2019-0155).
//
// The caller serialises all calls (one lock). g9Pump() does the work; call it on an interrupt or from a timer.
// SPDX-License-Identifier: MIT
#pragma once
#include <stdint.h>
#include <stddef.h>

struct G9Mem {                          // DMA memory, zeroed, write-back cached (the chip shares the CPU's last level cache)
	void *cpu;
	uint64_t *bus;                      // address of each 4 KB page as the chip sees it
	uint32_t pages;
	void *handle;                       // the supplier's
};

struct G9Ops {
	void *ctx;
	uint32_t (*rd)(void *ctx, uint32_t reg);            // BAR 0, below 2 MB
	void (*wr)(void *ctx, uint32_t reg, uint32_t v);
	uint64_t (*rdPte)(void *ctx, uint32_t entry);       // GGTT entry (BAR 0 + 8 MB + entry * 8), always all 64 bits at once
	void (*wrPte)(void *ctx, uint32_t entry, uint64_t v);
	uint64_t (*now)(void *ctx);                         // ns
	void (*delay)(void *ctx, uint32_t us);
	bool (*alloc)(void *ctx, uint32_t pages, G9Mem *out);
	void (*free)(void *ctx, G9Mem *m);
	void *(*heap)(void *ctx, size_t n);                 // ordinary kernel memory, zeroed
	void (*unheap)(void *ctx, void *p, size_t n);
	void (*log)(void *ctx, const char *fmt, ...) __attribute__((format(printf, 2, 3)));
};

enum { G9_SKL = 1, G9_KBL, G9_CFL, G9_CML };
struct G9Chip { uint16_t device; uint8_t family, gt; const char *name; };
const G9Chip *g9Probe(uint16_t device);                 // nullptr: a chip we don't know, hands off

struct G9Config {
	uint16_t device;
	uint8_t revision;                   // PCI revision
	uint32_t ggttEntries;               // from GMCH_CTL (g9GgttEntries)
	uint32_t border;                    // the first entry above the CPU's aperture. Those below it are the display's (AnathemaFB)
};
uint32_t g9GgttEntries(uint16_t gmchCtl);               // PCI config 0x50; 0: no GGTT

enum {
	G9_GUARD = 128,                     // entries above the display's range that we leave alone: it reads ahead
	G9_SPACES = 64,                     // clients at once
	G9_CTX_PAGES = 22,                  // GEN9_LR_CONTEXT_RENDER_SIZE
	G9_RING_PAGES = 4,
	G9_JOBS = 32,                       // jobs of one client waiting or running
	G9_JOB_BATCHES = 16,
};
enum { G9_OK = 0, G9_EINVAL = -1, G9_ENOMEM = -2, G9_EFULL = -3, G9_EDEAD = -4, G9_ELOST = -5 };
enum { G9_MAP_READONLY = 1, G9_MAP_UNCACHED = 2 };

struct G9Table;                         // a page table of any level (g9.cpp)
struct G9Batch { uint64_t va; uint32_t bytes; };        // 8 byte aligned, ends with MI_BATCH_BUFFER_END

struct G9Space {
	bool open, dead;                    // dead: it hung the engine, nothing more is taken from it
	uint32_t idx;
	uint32_t ggtt;                      // first of its entries: context image, then ring
	G9Mem ctx, ring;
	G9Table *top;
	G9Mem scratch;                      // 4 pages: a scratch page and scratch tables of its own; a shared one would be a window between clients
	uint32_t put;                       // bytes, where we write next in the ring
	bool flush;                         // something was unmapped: the chip's TLB has to go before its pages do
	bool prune;                         // a page table has become empty
	bool hold;                          // someone waits for its end: nothing more of it goes to the chip
	uint64_t submitted, issued, completed, good;        // its own job numbers. issued: given to the chip. completed: nothing of it runs any more, also after a hang; good: the last that the chip finished
	uint64_t usedAt;                    // when it last had the engine
	uint32_t tail[G9_JOBS];             // where job n ends in the ring, at n % G9_JOBS
};

struct G9Stats { uint64_t jobs, runs, hangs, resets, tlb, csb; };

struct G9 {
	G9Ops ops;
	G9Config cfg;
	const G9Chip *chip;
	bool up, lost;                      // lost: the engine no longer works; nothing runs until the next g9Start
	bool awake;                         // the chip has acknowledged forcewake
	bool stuck;                         // it didn't even answer the reset: it may still use its memory, so none is given back
	uint8_t slices, subslices;          // masks, from the fuses
	uint32_t eus;
	uint32_t base;                      // our first GGTT entry
	uint32_t waLines;                   // length of the batch that runs at each change of context, in cache lines
	G9Mem fixed;                        // status page, breadcrumbs, workaround batch, chip's scratch, golden batch
	G9Mem golden;                       // a context as the chip saved it, from which each new one starts
	G9Space space[G9_SPACES];
	G9Space *run;                       // whose context is on the chip
	uint32_t csb;                       // the last status entry read
	uint64_t runSince, limitNs;         // of the job that runs; how long one may take
	G9Stats st;
};

int g9Start(G9 *h, const G9Ops *ops, const G9Config *cfg);      // h zeroed by the caller
void g9Stop(G9 *h);                                     // engine stopped, our GGTT entries empty, memory given back
void g9Pump(G9 *h);                                     // retires, detects hangs, gives the chip the next client
bool g9Idle(const G9 *h);

G9Space *g9Open(G9 *h, int *err);
void g9Close(G9 *h, G9Space *s);                        // drops what waits, waits for what runs (or resets the engine)
int g9Map(G9 *h, G9Space *s, uint64_t va, const uint64_t *bus, uint64_t pages, uint32_t flags);
int g9Unmap(G9 *h, G9Space *s, uint64_t va, uint64_t pages);
// After G9_OK the chip can't reach pages unmapped before: only then may they be given back. G9_EFULL: not yet, ask again soon; until
// then nothing more of s starts. G9_ELOST: the chip doesn't answer, keep the pages for good
int g9TryQuiesce(G9 *h, G9Space *s);
bool g9Quiesce(G9 *h, G9Space *s);                      // the same, waiting. False: keep the pages for good
int g9Submit(G9 *h, G9Space *s, const G9Batch *b, uint32_t n, uint64_t *seq);
uint32_t g9Leftovers(G9 *h);                            // GGTT entries that are in use without a client: 0
