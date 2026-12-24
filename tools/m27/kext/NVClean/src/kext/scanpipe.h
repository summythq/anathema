// scanpipe.h: frames from the accelerator's display pipe (AnathemaGA, AnaScanout.h) onto the lit surface.
// SPDX-License-Identifier: MIT
#ifndef NVCLEAN_SCANPIPE_H
#define NVCLEAN_SCANPIPE_H
#include "AnaScanout.h"
#include "scantwin.h"

struct ScanPipe;
class IOService;
// va: the lit surface's kernel mapping, 32-bit pixels, pitch bytes a row. NULL when there is no memory or no thread. owner gets three
// properties: NVCleanPipeFrames, frames shown; NVCleanPipePicture and NVCleanPipeBlack, looks at the shown surface's memory, one a
// second while frames come, that found a picture or only black.
ScanPipe *scan_create(IOService *owner, void *va, uint32_t width, uint32_t height, uint32_t pitch, uint32_t refreshMilliHz);
void scan_destroy(ScanPipe *p);                     // ends the thread; no frame is touched after it returns
// These follow AnaScanoutOps' rules of the same names. p may be NULL.
IOReturn scan_show(ScanPipe *p, AnaScanoutFrame *f);
bool scan_done(ScanPipe *p, uint64_t seq);
void scan_release(ScanPipe *p);
IOReturn scan_events(ScanPipe *p, AnaScanoutEventFn *fn, void *arg);
// For tests, while the desktop runs (NVCleanGPU::setProperties, for the administrator only); nothing without a pipe.
void scan_hold(bool on);                            // nvc_pipehold
void scan_queue(bool own);                          // nvc_pipequeue
void scan_measure(bool on);                         // true: from now on; false: that was it
bool scan_gap_line(uint32_t line, char *b, size_t size);    // what was measured: 0 the summary, then the longest gaps. false: no more
#endif
