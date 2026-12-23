// vblank.h: the display's vertical blank, for those who registered for IOFramebuffer's 'vbl ' interrupt: IOFramebuffer itself
// and WindowServer's display pipe (AnaScanout.h, kAnaScanoutHardwareVBL).
//
// The time comes from the card's display engine: RM's vertical blank callback (class NV9010), nvc_vblank_start in
// src/nvos/kms.c. On Turing the newer way through the core channel's semaphores does not exist. When the card's signal does
// not come, a timer with the mode's refresh rate goes on in its place (vblpace.h). nvc_vbl=0: none of this, and the
// accelerator runs its own timer as before; nvc_vbl=2: the timer alone, to compare.
// SPDX-License-Identifier: MIT
#pragma once
#include "../mk.h"

struct Vblank;
typedef void VblReportFn(void *ctx, const char *text, uint64_t byCard, uint64_t byTimer);    // about once a second, on its thread

// It runs on the timer until the display is lit: whoever asks for it first (the accelerator does so before the card's start) is served from then on.
Vblank *vbl_create(uint32_t refreshMilliHz, VblReportFn *report, void *ctx);
void vbl_lit(Vblank *v, uint32_t refreshMilliHz, bool askCard);         // the display shows this mode now: its rate, and the card's own signal
void vbl_destroy(Vblank *v);            // a thread that can block; no calls into v any more
// proc(target, ref) at every blank while it is on, on a thread of its own and with no lock held. A new one is off.
// NULL: no room. The result is the reference for the other two calls.
void *vbl_add(Vblank *v, void (*proc)(void *target, void *ref), void *target, void *ref);
bool vbl_set(Vblank *v, void *which, bool on);          // any thread, also with a spin lock held. false: not one of ours
bool vbl_remove(Vblank *v, void *which);                // proc does not run any more when it returns (unless proc called it)
