# The AMFI stand-in's slot-0x1c8 boolean entitlement query (crates/anathema-xboot/src/boot_data.rs,
# AMFI_DENY_CODE). IOTaskHasEntitlement(task, key) calls it as (proc, key) and takes 0 for "has it". The plain
# stand-in answered 0 to every key, so every process held every boolean entitlement, including the ones that
# restrict their holder (single-jit: one JIT region per process, which V8 cannot live with). This answers 1 (not
# held) when the FNV-1a 64 hash of the key is in the zero-terminated table that follows the code, else 0 as before.
# The loader writes the table from AMFI_DENIED_ENTITLEMENTS. No kernel addresses: the same bytes serve every kernel.
#   clang --target=x86_64-unknown-none -c amfi_deny.s -o amfi_deny.o && llvm-objcopy -O binary -j .text amfi_deny.o
	.intel_syntax noprefix
	.text
amfi_query_bool:
	xor	eax, eax
	test	rsi, rsi
	jz	9f
	movabs	rdx, 0xcbf29ce484222325
	movabs	rcx, 0x100000001b3
1:	movzx	r8d, byte ptr [rsi]
	test	r8d, r8d
	jz	2f
	xor	rdx, r8
	imul	rdx, rcx
	inc	rsi
	jmp	1b
2:	lea	rsi, [rip + amfi_deny_table]
3:	mov	rcx, [rsi]
	test	rcx, rcx
	jz	9f
	add	rsi, 8
	cmp	rcx, rdx
	jne	3b
	mov	eax, 1
9:	ret
	.p2align 3, 0xcc
amfi_deny_table:
