# native test of the real rt/aot_x86.s on Linux: our own async-like callers, our own _aot_enter_c
	.intel_syntax noprefix
	.text
# entry stub like m27aot's _E_: r10 = entry word from `word`
	.globl estub
estub:	lea r11, [rip+estub]
	mov r10, [rip+word]
	jmp _aot_enter
# long shift(void): calls `callfn` the way the Swift runtime calls a resume function (call; sub rsp, 8) and returns
# how many bytes rsp is too low afterwards. rbp stays the frame pointer, as in the runtime's caller.
	.globl shift
shift:	push rbp
	mov rbp, rsp
	push rbx
	push r12
	push r13
	push r14
	push r15
	sub rsp, 56
	mov rbx, rsp
	mov [rip+keep], rbx
	mov r15, rbp
	mov edi, 1
	call [rip+callfn]
	.byte 0x48,0x83,0xec,0x08
	mov rax, [rip+keep]
	sub rax, rsp
	lea rsp, [rbp-40]
	pop r15
	pop r14
	pop r13
	pop r12
	pop rbx
	pop rbp
	ret
# long plain_shift(void): an ordinary call of an entry, followed by `sub rsp, 8` as padding for a later call's stack
# arguments: how far rsp is from where that padding should leave it (0; -8 when the callee popped 8 bytes).
	.globl plain_shift
plain_shift:	push rbp
	mov rbp, rsp
	push rbx
	push r12
	push r13
	push r14
	push r15
	sub rsp, 56
	mov [rip+keep], rsp
	call estub
	.byte 0x48,0x83,0xec,0x08
	mov rax, [rip+keep]
	sub rax, rsp
	sub rax, 8
	lea rsp, [rbp-40]
	pop r15
	pop r14
	pop r13
	pop r12
	pop rbx
	pop rbp
	ret
	.globl __Unwind_Resume
__Unwind_Resume: ud2
	.globl _aot_enter_typed_c, _aot_setjmp_c
_aot_enter_typed_c: ud2
_aot_setjmp_c: ud2
	.data
	.globl word, callfn
word:	.quad 0
callfn:	.quad 0
keep:	.quad 0
	.section .note.GNU-stack,"",@progbits
