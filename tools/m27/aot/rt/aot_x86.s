# m27aot x86_64 runtime glue (Intel syntax). Offsets match xframe/eframe in aot.h.
	.intel_syntax noprefix
	.text

# void aot_enter(void): reached by jmp from an E_ stub with r11 = unit fn, r10 = entry index.
	.globl _aot_enter
	.p2align 4
_aot_enter:
	push rbp
	mov rbp, rsp
	sub rsp, 400
	mov [rsp+368], rbx
	mov [rsp+376], r15
	mov [rsp+0], rdi
	mov [rsp+8], rsi
	mov [rsp+16], rdx
	mov [rsp+24], rcx
	mov [rsp+32], r8
	mov [rsp+40], r9
	mov [rsp+48], rax
	mov [rsp+56], r12
	mov [rsp+64], r13
	mov [rsp+72], r14
	mov [rsp+80], r11
	mov [rsp+88], r10
	lea rax, [rbp+8]
	mov [rsp+96], rax
	movdqu [rsp+112], xmm0
	movdqu [rsp+128], xmm1
	movdqu [rsp+144], xmm2
	movdqu [rsp+160], xmm3
	movdqu [rsp+176], xmm4
	movdqu [rsp+192], xmm5
	movdqu [rsp+208], xmm6
	movdqu [rsp+224], xmm7
	mov rdi, rsp
	call _aot_enter_c
	# an exception left the lifted code (aot_eh.c): go on unwinding in our caller. Every callee-saved
	# register still holds the caller's value here.
	mov rdi, [rsp+384]
	test rdi, rdi
	jnz Lenter_resume
	mov rax, [rsp+240]
	mov rdx, [rsp+248]
	mov rcx, [rsp+256]
	mov r8, [rsp+264]
	mov r12, [rsp+272]
	mov r13, [rsp+280]
	mov r14, [rsp+288]
	movdqu xmm0, [rsp+304]
	movdqu xmm1, [rsp+320]
	movdqu xmm2, [rsp+336]
	movdqu xmm3, [rsp+352]
	# Swift async (swifttailcc) callers on x86_64 expect the callee to pop 8 bytes and follow
	# the call with `sub rsp, 8` (48 83 ec 08). The runtime calls a task's resume function that
	# way (swift_job_run), and async code reaches continuations by jmp, which keeps that return
	# address. Answer such a call with `ret 8`, or the caller's stack ends up 8 bytes off. Only an async function
	# can be called that way: an entry whose arm code returns with `ret` (bit 32 of the entry word, set by
	# m27aot) always returns plainly, since an ordinary call can be followed by the same bytes (padding before
	# the next call's stack arguments; SwiftUI's confirmationDialog calls its message closure so).
	test byte ptr [rsp+92], 1
	jnz Lenter_plain
	mov r11, [rbp+8]
	cmp dword ptr [r11], 0x08ec8348
	je Lenter_pop8
Lenter_plain:
	leave
	ret
Lenter_pop8:
	leave
	ret 8
Lenter_resume:
	call qword ptr [rip + __Unwind_Resume@GOTPCREL]
	ud2
	.globl _aot_enter_end
_aot_enter_end:

# void aot_xcall(xframe *f)
	.globl _aot_xcall
	.p2align 4
_aot_xcall:
	push rbp
	mov rbp, rsp
	push rbx
	push r12
	push r13
	push r14
	push r15
	sub rsp, 8
	mov rbx, rdi
	# the frame at [rbp-48], where the unwind rule and the personality of this function look for it
	mov [rbp-48], rdi
	mov qword ptr [rbx+296], 0
	mov rcx, [rbx+88]
	lea rax, [rcx*8+15]
	and rax, -16
	sub rsp, rax
	mov rsi, [rbx+96]
	xor edx, edx
1:
	cmp rdx, rcx
	jae 2f
	mov rax, [rsi+rdx*8]
	mov [rsp+rdx*8], rax
	inc rdx
	jmp 1b
2:
	movdqu xmm0, [rbx+112]
	movdqu xmm1, [rbx+128]
	movdqu xmm2, [rbx+144]
	movdqu xmm3, [rbx+160]
	movdqu xmm4, [rbx+176]
	movdqu xmm5, [rbx+192]
	movdqu xmm6, [rbx+208]
	movdqu xmm7, [rbx+224]
	mov rdi, [rbx+0]
	mov rsi, [rbx+8]
	mov rdx, [rbx+16]
	mov rcx, [rbx+24]
	mov r8, [rbx+32]
	mov r9, [rbx+40]
	mov r12, [rbx+56]
	mov r13, [rbx+64]
	mov r14, [rbx+72]
	mov rax, [rbx+48]
	call qword ptr [rbx+80]
	mov [rbx+240], rax
	mov [rbx+248], rdx
	mov [rbx+256], rcx
	mov [rbx+264], r8
	mov [rbx+272], r12
	mov [rbx+280], r13
	mov [rbx+288], r14
	movdqu [rbx+304], xmm0
	movdqu [rbx+320], xmm1
	movdqu [rbx+336], xmm2
	movdqu [rbx+352], xmm3
Lxcall_out:
	lea rsp, [rbp-40]
	pop r15
	pop r14
	pop r13
	pop r12
	pop rbx
	pop rbp
	ret
# An exception thrown under the call above is brought here by the unwinder (aot_eh.c), with rax = the
# _Unwind_Exception: hand it to the caller in the frame instead of a result.
	.globl _aot_xcall_land
_aot_xcall_land:
	mov rbx, [rbp-48]
	mov [rbx+296], rax
	jmp Lxcall_out
	.globl _aot_xcall_end
_aot_xcall_end:

# u64 aot_svc_raw(u64 nr, u64 *args, u64 *carry)
	.globl _aot_svc_raw
	.p2align 4
_aot_svc_raw:
	push rbx
	mov rbx, rdx
	mov rax, rdi
	mov rdi, [rsi+0]
	mov rdx, [rsi+16]
	mov r10, [rsi+24]
	mov r8, [rsi+32]
	mov r9, [rsi+40]
	mov rsi, [rsi+8]
	syscall
	setc cl
	movzx ecx, cl
	mov [rbx], rcx
	pop rbx
	ret

# u64 aot_gs_read(u64 slot)
	.globl _aot_gs_read
	.p2align 4
_aot_gs_read:
	mov rax, gs:[rdi*8]
	ret

# Typed entry: r11 = tentry*, from a T_ stub.
	.globl _aot_enter_typed
	.p2align 4
_aot_enter_typed:
	push rbp
	mov rbp, rsp
	sub rsp, 400
	mov [rsp+368], rbx
	mov [rsp+376], r15
	mov [rsp+0], rdi
	mov [rsp+8], rsi
	mov [rsp+16], rdx
	mov [rsp+24], rcx
	mov [rsp+32], r8
	mov [rsp+40], r9
	mov [rsp+48], rax
	mov [rsp+56], r12
	mov [rsp+64], r13
	mov [rsp+72], r14
	mov [rsp+80], r11
	mov qword ptr [rsp+88], 0
	lea rax, [rbp+8]
	mov [rsp+96], rax
	movdqu [rsp+112], xmm0
	movdqu [rsp+128], xmm1
	movdqu [rsp+144], xmm2
	movdqu [rsp+160], xmm3
	movdqu [rsp+176], xmm4
	movdqu [rsp+192], xmm5
	movdqu [rsp+208], xmm6
	movdqu [rsp+224], xmm7
	mov rdi, rsp
	call _aot_enter_typed_c
	# an exception left the lifted code (aot_eh.c): go on unwinding in our caller. Every callee-saved
	# register still holds the caller's value here.
	mov rdi, [rsp+384]
	test rdi, rdi
	jnz Ltyped_resume
	mov rax, [rsp+240]
	mov rdx, [rsp+248]
	mov rcx, [rsp+256]
	mov r8, [rsp+264]
	mov r12, [rsp+272]
	mov r13, [rsp+280]
	mov r14, [rsp+288]
	movdqu xmm0, [rsp+304]
	movdqu xmm1, [rsp+320]
	movdqu xmm2, [rsp+336]
	movdqu xmm3, [rsp+352]
	# an Objective-C method, never an async (callee-pop) function: a plain `ret` whatever follows the call
	# (see aot_enter)
	leave
	ret
Ltyped_resume:
	call qword ptr [rip + __Unwind_Resume@GOTPCREL]
	ud2
	.globl _aot_enter_typed_end
_aot_enter_typed_end:
