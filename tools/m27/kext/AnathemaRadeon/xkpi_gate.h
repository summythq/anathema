/* SPDX-License-Identifier: MIT */
/* Which DRM ioctls the user-space gate lets through (xkpi_gate.c), and what it changes in them. Plain C without kernel headers:
 * tests/gate_rules.c runs it on the host. Command numbers and offsets are the uapi's (drm.h, amdgpu_drm.h); xkpi_gate.c checks
 * them against the headers at compile time. */
#ifndef XKPI_GATE_H
#define XKPI_GATE_H

/* XKG_ZERO: the 32 bits at that offset must be 0. XKG_WAIT: an absolute deadline (uptime ns) at that offset, cut to now + slice.
 * XKG_CTX: operations up to XKG_CTX_LAST_OP at that offset. Any other command is refused: what is left out needs file
 * descriptors (PRIME, sync files, eventfd) or a master (SCHED, modesetting). USERPTR never reaches amdgpu, which would follow the
 * program's page tables: AnathemaRadeon.cpp answers it with pages that stay wired (xkpi_gate_import) */
enum { XKG_NO, XKG_YES, XKG_WAIT, XKG_ZERO, XKG_CTX };

#define XKG_CTX_LAST_OP 5	/* AMDGPU_CTX_OP_GET_STABLE_PSTATE */

struct xkg_rule { unsigned char nr, kind, off; };

static const struct xkg_rule xkg_rules[] = {
	{ 0x00, XKG_YES, 0 },	/* VERSION */
	{ 0x09, XKG_YES, 0 },	/* GEM_CLOSE */
	{ 0x0c, XKG_YES, 0 },	/* GET_CAP */
	{ 0x40, XKG_YES, 0 },	/* AMDGPU_GEM_CREATE */
	{ 0x41, XKG_YES, 0 },	/* AMDGPU_GEM_MMAP */
	{ 0x42, XKG_CTX, 0 },	/* AMDGPU_CTX: all but SET_STABLE_PSTATE, which holds the whole GPU at its peak clock */
	{ 0x43, XKG_YES, 0 },	/* AMDGPU_BO_LIST */
	{ 0x44, XKG_YES, 0 },	/* AMDGPU_CS */
	{ 0x45, XKG_YES, 0 },	/* AMDGPU_INFO */
	{ 0x46, XKG_YES, 0 },	/* AMDGPU_GEM_METADATA */
	{ 0x47, XKG_WAIT, 8 },	/* AMDGPU_GEM_WAIT_IDLE */
	{ 0x48, XKG_YES, 0 },	/* AMDGPU_GEM_VA */
	{ 0x49, XKG_WAIT, 8 },	/* AMDGPU_WAIT_CS */
	{ 0x50, XKG_ZERO, 4 },	/* AMDGPU_GEM_OP: only GET_GEM_CREATE_INFO; memory a program maps or lent cannot be placed elsewhere */
	{ 0x52, XKG_WAIT, 16 },	/* AMDGPU_WAIT_FENCES */
	{ 0x53, XKG_YES, 0 },	/* AMDGPU_VM */
	{ 0x54, XKG_ZERO, 24 },	/* AMDGPU_FENCE_TO_HANDLE: only to a sync object, not to a file descriptor */
	{ 0xbf, XKG_YES, 0 },	/* SYNCOBJ_CREATE */
	{ 0xc0, XKG_YES, 0 },	/* SYNCOBJ_DESTROY */
	{ 0xc3, XKG_WAIT, 8 },	/* SYNCOBJ_WAIT */
	{ 0xc4, XKG_YES, 0 },	/* SYNCOBJ_RESET */
	{ 0xc5, XKG_YES, 0 },	/* SYNCOBJ_SIGNAL */
	{ 0xca, XKG_WAIT, 16 },	/* SYNCOBJ_TIMELINE_WAIT */
	{ 0xcb, XKG_YES, 0 },	/* SYNCOBJ_QUERY */
	{ 0xcc, XKG_YES, 0 },	/* SYNCOBJ_TRANSFER */
	{ 0xcd, XKG_YES, 0 },	/* SYNCOBJ_TIMELINE_SIGNAL */
};

/* 1: let the command through, with data (size bytes, a kernel copy) adjusted; 0: refuse it */
static inline int
xkg_check(unsigned int cmd, void *data, unsigned int size, unsigned long long now, unsigned long long slice)
{
	const struct xkg_rule *r = 0;
	unsigned long long t;
	unsigned int i, what;

	if ((cmd >> 8 & 0xff) != 'd')
		return (0);
	for (i = 0; i < sizeof(xkg_rules) / sizeof(xkg_rules[0]); i++)
		if (xkg_rules[i].nr == (cmd & 0xff))
			r = &xkg_rules[i];
	if (r == 0)
		return (0);
	if (r->kind == XKG_WAIT) {
		if (size < r->off + sizeof(t))
			return (0);
		__builtin_memcpy(&t, (char *)data + r->off, sizeof(t));
		if (t > now + slice) {
			t = now + slice;
			__builtin_memcpy((char *)data + r->off, &t, sizeof(t));
		}
	} else if (r->kind == XKG_ZERO) {
		if (size < r->off + sizeof(what))
			return (0);
		__builtin_memcpy(&what, (char *)data + r->off, sizeof(what));
		if (what != 0)
			return (0);
	} else if (r->kind == XKG_CTX) {
		if (size < r->off + sizeof(what))
			return (0);
		__builtin_memcpy(&what, (char *)data + r->off, sizeof(what));
		if (what > XKG_CTX_LAST_OP)
			return (0);
	}
	return (1);
}
#endif
