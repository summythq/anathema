# The AMFI stand-in's slot-0x1c8 boolean entitlement query (crates/anathema-xboot/src/boot_data.rs,
# AMFI_DENY_CODE). IOTaskHasEntitlement(task, key) calls it as (proc, key) and takes 0 for "has it". The plain
# stand-in answered 0 to every key, so every process held every boolean entitlement, including the ones that
# restrict their holder (single-jit: one JIT region per process, which V8 cannot live with). The FNV-1a 64 hash of
# the key is looked up in the two zero-terminated tables that follow the code:
#   first table (AMFI_ASKED_ENTITLEMENTS): the program's own entitlements decide. The slot-0x1e8 lookup fetches the
#     value; only a real `true` counts. These are keys a few system services must hold and nobody else may.
#   second table (AMFI_DENIED_ENTITLEMENTS): 1, not held, for everybody.
# Any other key: 0 as before.
# The loader writes the tables and the two pointers (the slot-0x1e8 stub and the kernel's kOSBooleanTrue, both 0 when
# it has no addresses for the kernel: the first table's keys are then not held either).
#   clang --target=x86_64-unknown-none -c amfi_deny.s -o amfi_deny.o && llvm-objcopy -O binary -j .text amfi_deny.o
	.intel_syntax noprefix
	.text
amfi_query_bool:
	xor	eax, eax
	test	rsi, rsi
	jz	9f
	movabs	rdx, 0xcbf29ce484222325
	movabs	rcx, 0x100000001b3
	mov	r9, rsi
1:	movzx	r8d, byte ptr [r9]
	test	r8d, r8d
	jz	2f
	xor	rdx, r8
	imul	rdx, rcx
	inc	r9
	jmp	1b
2:	lea	r9, [rip + amfi_tables]
3:	mov	rcx, [r9]
	add	r9, 8
	test	rcx, rcx
	jz	4f
	cmp	rcx, rdx
	jne	3b
	jmp	5f
4:	mov	rcx, [r9]
	test	rcx, rcx
	jz	9f
	add	r9, 8
	cmp	rcx, rdx
	jne	4b
	inc	eax
9:	ret
5:	push	rbx			# the key is in the first table: ask the program's own entitlements
	sub	rsp, 16
	mov	ebx, 1
	mov	rax, [rip + amfi_copy_entitlement]
	test	rax, rax
	jz	7f
	mov	rdx, rsp
	and	qword ptr [rdx], 0
	call	rax			# (proc, key, &value): 0 and a retained value, or 1
	mov	rdi, [rsp]
	test	rdi, rdi
	jz	7f
	mov	rax, [rip + amfi_true]
	mov	rax, [rax]		# kOSBooleanTrue is a C++ reference: it holds the address of the variable
	cmp	rdi, [rax]
	jne	6f
	xor	ebx, ebx
6:	mov	rax, [rdi]
	call	[rax + 0x28]		# release
7:	mov	eax, ebx
	add	rsp, 16
	pop	rbx
	ret
	.p2align 3, 0xcc
amfi_copy_entitlement:
	.quad	0
amfi_true:
	.quad	0
amfi_tables:
