// cursor.h: the mouse pointer on the card's cursor plane.
//
// IOFramebuffer calls setCursorImage and setCursorState with a spin lock held, so nothing here that they reach may sleep,
// allocate or wait for the card: a move is two register writes, a new picture is a copy in system memory. A timer thread
// brings pictures to video memory and has the modesetting core show them.
// SPDX-License-Identifier: MIT
#pragma once
#include "../mk.h"

struct HwCursor;
enum { CUR_DIM = 256, CUR_SLOTS = 4 };      // the plane's largest picture (NVC57A and later), IOFramebuffer's largest too

struct CursorStats { uint32_t moves, late, pictures, same, refused, hides, worstUs; };

// The plane has stopped taking pictures or positions and is switched off: on the timer's thread, once.
typedef void CursorLostFn(void *ctx);
// Now and then while the pointer is used, on the timer's thread.
typedef void CursorStatsFn(void *ctx, const CursorStats *s);

HwCursor *cur_create(const nvc_cursor_hw *hw, uint32_t width, uint32_t height, uint32_t refreshMilliHz, CursorLostFn *lost,
                     CursorStatsFn *stats, void *ctx);
void cur_destroy(HwCursor *c);              // a thread that can block; no calls into c any more
// One picture at a time (IOFramebuffer's lock): CUR_DIM * CUR_DIM ARGB pixels to fill (straight alpha), w * h of them used,
// without gaps between the rows; then cur_picture.
uint32_t *cur_buffer(HwCursor *c);
bool cur_picture(HwCursor *c, uint32_t w, uint32_t h);
bool cur_state(HwCursor *c, int32_t x, int32_t y, bool visible);    // the picture's top left corner
bool cur_works(HwCursor *c);
