# macOS 27 DiskArbitration clients against Tahoe's diskarbitrationd.
#
# 27 added two routines to the DiskArbitration MIG subsystem, CopyAllDiskDescriptions (id 1) and
# mkdirWithAuditToken (id 18), which shifts the ids of the rest. The daemon dispatches with libdispatch's
# dispatch_mach_mig_demux, which indexes the subsystem's routine table by msgh_id itself and answers with
# msgh_id + 100, so the ids cannot just be rewritten: the table has to be in 27's order. It has no room to grow in
# place, so demux27 stands in for the daemon's one call to dispatch_mach_mig_demux, builds the 22-entry table on
# the stack from Tahoe's 20 and passes that one on. The two new ids are answered MIG_BAD_ID.
#
# Position independent; assembled for a fixed spot in the daemon's __TEXT padding (see fix88-patch-da.py).
# With -DTEST the two references into the daemon go to the test's own symbols.

#define CAVE   0x22dc0		/* where this code lands (offset from the mach header) */
#define DEMUX  0x1e258		/* the daemon's stub for _dispatch_mach_mig_demux */
#define NDRGOT 0x236e8		/* the daemon's GOT slot for _NDR_record */

	.text
	.globl _demux27
_demux27:				/* (context, subsystems, count, dmsg) */
Lstart:
	pushq %rbp
	movq %rsp, %rbp
	subq $0x3a0, %rsp		/* 0(%rsp): subsystem array, 0x10(%rsp): the table (0x20 + 22 * 40) */
	movq (%rsi), %r8		/* Tahoe's subsystem, already rebased */
	leaq 0x10(%rsp), %rax
	movq %rax, (%rsp)
	movups (%r8), %xmm0		/* header: server, start, end, maxsize, reserved */
	movups %xmm0, 0x10(%rsp)
	movups 0x10(%r8), %xmm0
	movups %xmm0, 0x20(%rsp)
	movl $22, 0x1c(%rsp)		/* end */
	xorl %r9d, %r9d			/* 27 id */
Lloop:
	movl %r9d, %eax
	cmpl $1, %eax
	je Lhole
	cmpl $18, %eax
	je Lhole
	jb Llow
	subl $2, %eax			/* 19..21 */
	jmp Lcopy
Llow:
	cmpl $1, %eax
	jb Lcopy			/* 0 */
	decl %eax			/* 2..17 */
Lcopy:
	leal (%rax,%rax,4), %eax
	leaq 0x20(%r8,%rax,8), %r10	/* Tahoe's descriptor */
	leal (%r9,%r9,4), %eax
	leaq 0x30(%rsp,%rax,8), %r11
	movups (%r10), %xmm0
	movups %xmm0, (%r11)
	movups 0x10(%r10), %xmm0
	movups %xmm0, 0x10(%r11)
	movq 0x20(%r10), %rax
	movq %rax, 0x20(%r11)
	jmp Lnext
Lhole:
	leal (%r9,%r9,4), %eax
	leaq 0x30(%rsp,%rax,8), %r11
	xorps %xmm0, %xmm0
	movups %xmm0, (%r11)
	movups %xmm0, 0x10(%r11)
	leaq Lbadid(%rip), %rax
	movq %rax, 8(%r11)		/* stub routine */
	movq $0x24, 0x20(%r11)		/* max reply size */
Lnext:
	incl %r9d
	cmpl $22, %r9d
	jb Lloop
	movq %rsp, %rsi
	movl $1, %edx
#ifdef TEST
	callq _mock_demux
#else
	.byte 0xe8
	.long DEMUX - (CAVE + (. - Lstart) + 4)
#endif
	leave
	ret

Lbadid:					/* MIG stub (request, reply): NDR record and MIG_BAD_ID */
#ifdef TEST
	movq _mock_ndrp(%rip), %rax
#else
	.byte 0x48, 0x8b, 0x05
	.long NDRGOT - (CAVE + (. - Lstart) + 4)
#endif
	movq (%rax), %rax
	movq %rax, 0x18(%rsi)
	movl $-303, 0x20(%rsi)
	ret
