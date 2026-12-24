// cardcopy.h: the card's copy engine brings a frame from its IOSurface's pages to the lit surface, for scanpipe.cpp.
// SPDX-License-Identifier: MIT
#ifndef NVCLEAN_CARDCOPY_H
#define NVCLEAN_CARDCOPY_H
#include <stdint.h>
class IOMemoryDescriptor;

struct CardCopy;
struct nvc_accel_conn;
// NULL: the card takes no work, or something failed (the log says what); the processor copies then.
CardCopy *card_copy_create(uint32_t width, uint32_t height, uint32_t pitch);
void card_copy_destroy(CardCopy *c);
// Surface sid's picture is in memory that connection from has mapped at va (accel.h, nvc_accel_bo_at): shown from there until
// it is cleared. owner: whose it is. The caller keeps from alive and its mappings unchanged meanwhile.
int card_twin_set(CardCopy *c, const void *owner, uint32_t sid, nvc_accel_conn *from, uint64_t va, uint64_t size, uint32_t pitch);
void card_twin_clear(CardCopy *c, const void *owner, uint32_t sid);     // sid 0: all of the owner's
bool card_twin_is_set(CardCopy *c, uint32_t sid);
// The surface's own pages are older than its picture. After a failure that holds until the owner clears the twin, which it
// does when it has written the picture into the pages.
bool card_twin_stale(CardCopy *c, uint32_t sid);
// The whole picture, lit surface's size, stride bytes a row from offset off of md. Returns when it is there. false:
// nothing is known to be there, copy by processor. One thread only. The pages of md stay wired for a while (the last
// few surfaces are kept mapped).
// *twin: it came from the surface's twin.
// to: where in the lit memory the picture goes (0, or nvc_display_second).
bool card_copy(CardCopy *c, uint32_t sid, IOMemoryDescriptor *md, uint64_t off, uint32_t stride, uint64_t to, bool *twin);
// The copies wait in the graphics engine's queue, behind whatever is drawn at that moment, or with own on a copy engine that nothing else uses.
// The first is what has run on cards; the second can be asked for with nvc_pipequeue=1 or here.
void card_copy_queue(CardCopy *c, bool own);
void card_copy_prepare(CardCopy *c);        // the copying thread, before a copy and with little on its stack: makes the queue that was asked for
bool card_copy_dead(const CardCopy *c);     // it failed: never again in this run
// A copy did not come in time, behind another program's work. It may still read its surface and write the picture until it is done, and until then
// there is no other: card_copy fails, twins stay mapped but do not count as set. By itself false again when that copy is done.
bool card_copy_waits(CardCopy *c);
#endif
