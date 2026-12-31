# CA::OGL::SWContext::create_surface_from_iosurface(int target, int x, int y, IOSurfaceRef) of QuartzCore 26C62, written again (fix273fl).
# The same calls as Apple's, and track_surface at the end, as MetalContext's version has it: push_surface aborts on a surface that its
# context does not track. 159 bytes in the 164 there are. The frame is Apple's, so the unwind entry stays right.
# test_swsurface.py links it to 26C62's addresses and compares it with gen_cache.py.
	.intel_syntax noprefix
	push rbp
	mov rbp, rsp
	push r15
	push r14
	push r13
	push r12
	push rbx
	push rdi
	dec esi
	jne 1f
	mov r15d, edx
	mov r14d, ecx
	mov rbx, r8
	mov rdi, r8
	xor edx, edx
	call IOSurfaceLock
	test eax, eax
	jne 1f
	mov rdi, rbx
	call IOSurfaceGetBaseAddress
	mov r12, rax
	mov rdi, rbx
	call IOSurfaceGetBytesPerRow
	mov r13, rax
	mov rdi, rbx
	call IOSurfaceGetHeight
	push 0
	push rax
	mov rdi, rbx
	call IOSurfaceGetWidth
	mov r9d, eax
	mov rsi, r12
	mov rdx, r13
	mov ecx, r15d
	mov r8d, r14d
	call create_surface_from_data
	test rax, rax
	je 2f
	mov [rax+0xc0], rbx
	mov rdi, rbx
	mov rbx, rax
	call CFRetain
	mov rdi, [rbp-0x30]
	mov rsi, rbx
	call track_surface
	mov rax, rbx
	jmp 2f
1:	xor eax, eax
2:	lea rsp, [rbp-0x28]
	pop rbx
	pop r12
	pop r13
	pop r14
	pop r15
	pop rbp
	ret
