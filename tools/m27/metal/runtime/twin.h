// SPDX-License-Identifier: MIT
// twin.h: a display's IOSurface whose picture stays in video memory (AnathemaGPU's SURFACE_TWIN). Only in WindowServer,
// only with a driver that has the call: NVClean with nvc_pipecopy=1 (the buffer is named by its GPU address), or AnathemaFB's
// virtio-gpu (ANVGPU_SURFACE_TWIN: the buffer is host-visible and named by its address in this process).
#pragma once
#include <stdint.h>
enum { kTwinShown = 1, kTwinSet = 2 };
bool anaTwinUsable();                  // asked once per process
bool anaTwinMapped();                  // the buffer has to be host-visible, and va is its address here
uint32_t anaTwinState(uint32_t sid);   // kTwin*: what the display driver says now
uint32_t anaTwinSet(uint32_t sid, uint64_t va, uint64_t size, uint32_t pitch);
void anaTwinClear(uint32_t sid);
// "scheduled" at submission (plist ScheduledAtSubmit, default on): the display driver holds a frame of a surface back
// while a command buffer that draws into it runs. Busy(sid, seq, true) before the command buffer is reported scheduled,
// false once its GPU work is done and the pages are written back; seq: the command buffer's submission number (rising,
// not 0; a frame waits only for marks with lower or equal numbers). false from Busy(.., true): the caller waits as before.
bool anaSurfaceBusyUsable();
bool anaSurfaceBusy(uint32_t sid, uint64_t seq, bool start);
