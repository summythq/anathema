# Intel syntax, Keystone. These three ten-byte entries replace CALL targets.
# Tail jumps preserve the original return PCs, stack arguments and alignment.
call collect
jmp 0xafd18c
call collect
jmp 0x400590
call collect
jmp 0x203110

collect:
push r11
lea r11, [rip - 0xc4d267]     # image base after 30 + 2 + 7 bytes
push r10
push r9
push r8
push rdi
push rsi
push rdx
push rcx
push rax
push r12
push r13
push r14
push r15
mov r10, [rsp + 0x70]
sub r10, r11

# Only the old xboot ANXLOG01 layout. Never probe the fixed RAM address
# until the kernel's relocated buffer points there with the expected size.
lea r14, [r11 + 0x6088000]
cmp [r11 + 0xe9ab48], r14
jne done
cmp dword ptr [r11 + 0xe78fb8], 0x3000
jne done
movabs rax, 0x3130474f4c584e41
cmp [r11 + 0x6000000], rax
jne done
add r14, 0x3000
cmp r10, 0x28fef5
jne reply

# Only the verified timeout callback -> timeout helper -> wait -> TRR chain.
# Check each return before looking further up this stack. No frame walk.
lea rax, [r11 + 0x28fa2e]
cmp [rbp + 8], rax
jne done
lea rax, [r11 + 0x28fe81]
cmp [rbp + 0x68], rax
jne done
lea rax, [r11 + 0x2a655c]
cmp [rbp + 0xb8], rax
jne done

# _PE_boot_args returns this pointer + 8. Bound all reads to CommandLine.
mov rdi, [r11 + 0x105c980]
test rdi, rdi
jz done
add rdi, 8
lea r13, [rdi + 1015]
movabs rax, 0x73757063786e612d
token:
cmp rdi, r13
ja done
cmp [rdi], rax
jne skip
cmp byte ptr [rdi + 8], 0
je enabled
cmp byte ptr [rdi + 8], 32
je enabled
skip:
cmp rdi, r13
ja done
cmp byte ptr [rdi], 0
je done
cmp byte ptr [rdi], 32
lea rdi, [rdi + 1]
jne skip
jmp token

enabled:
# One-shot publication claim, never retry or wait for a competing panic.
xor eax, eax
mov edi, 0x3143500a
lock cmpxchg dword ptr [r14], edi
jne done
mov rdi, r14
mov al, 87
call begin
mov eax, dword ptr gs:[0x20]
call word64
mov rax, rsi
call word64
mov eax, [rsp + 40]           # ecx passed to panic
call word64
mov eax, [rsi]
call word64
sub rsi, 0x74                 # thread retained across the wait
mov rax, [rsi + 0x728]
call word64
mov r13, [rsi + 0x4c0]
mov eax, 0xffffffff
test r13, r13
jz no_last
mov eax, [r13 + 0x48]
no_last:
call word64
mov r15d, [r11 + 0xe8cf94]
mov eax, r15d
call word64
mov rax, r9
call word64
mov rax, [rsp + 48]           # elapsed ticks
call word64
mov rax, rbx                  # timeout
call word64
call finish

# Snapshot before XNU sends debugger IPIs. Only stable cpu_data, never
# dereference a remote active thread, interrupt frame or stack pointer.
xor r12d, r12d
cpu:
cmp r12d, r15d
jae done
cmp r12d, 16
jae done
mov r13, [r11 + r12*8 + 0xe7b060]
test r13, r13
jz next
imul edi, r12d, 96
lea rdi, [r14 + rdi + 256]
mov al, 67
call begin
mov eax, r12d
call word64
mov rax, [r13 + 0x10]
call word64
mov rax, [r13 + 0x48]
call word64
mov rax, [r13 + 0x50]
call word64
mov rax, [r13 + 0x58]
call word64
call finish
next:
inc r12d
jmp cpu

reply:
# Only after W's commit marker. RBX is the local saved state at both
# the debugger IPI and the NMI entry (before its possible panic halt).
cmp dword ptr [r14], 0x3143500a
jne done
cmp word ptr [r14 + 174], 0x0a21
jne done
test rbx, rbx
jz done
cmp dword ptr [rbx], 0xf
jne done
mov eax, dword ptr gs:[0x20]
mov r12d, eax
cmp r12d, 16
jae done
imul edi, r12d, 144
lea rdi, [r14 + rdi + 1792]
cmp byte ptr [rdi], 0
jne done
mov al, 82
call begin
movzx eax, word ptr [rbx + 0xc0]
shl rax, 16
mov ax, [rbx + 0xa0]
shl rax, 16
or rax, r12
call word64
mov rax, qword ptr gs:[0x10]
call word64
test byte ptr [rbx + 0xc0], 3
jnz user
mov rax, [rbx + 0xb8]
call word64
mov rax, [rbx + 0xc8]
call word64
mov rax, [rbx + 0xd0]
call word64
mov r13, [rbx + 0x70]
mov rax, r13
call word64

# A frame is optional. Read only aligned, increasing pairs entirely on
# the already accessed saved-state page. Never follow a user stack.
mov r15d, 2
mov rsi, [rbx + 0xd0]
frame:
xor eax, eax
cmp r13, rsi
jb empty
test r13b, 7
jnz empty
mov rdx, r13
xor rdx, rbx
cmp rdx, 0x1000
jae empty
mov edx, r13d
and edx, 0xfff
cmp edx, 0xff0
ja empty
mov rax, [r13 + 8]
lea rsi, [r13 + 16]
mov r13, [r13]
call word64
dec r15d
jnz frame
jmp publish
user:
mov r15d, 6
xor eax, eax
empty:
call word64
dec r15d
jnz empty
publish:
call finish
done:
pop r15
pop r14
pop r13
pop r12
pop rax
pop rcx
pop rdx
pop rsi
pop rdi
pop r8
pop r9
pop r10
pop r11
ret

# ASCII survives ring_text's NUL removal. FNV-1a covers the prefix and
# fixed-width fields. A reset mid-record leaves no final '!\n'.
begin:
mov r8, rdi
mov dword ptr [rdi], 0x3143500a
mov [rdi + 4], al
mov byte ptr [rdi + 5], 58
add rdi, 6
ret
word64:
mov ecx, 16
digit:
rol rax, 4
mov edx, eax
and edx, 15
cmp dl, 10
jb decimal
add dl, 39
decimal:
add dl, 48
mov [rdi], dl
inc rdi
dec ecx
jnz digit
ret
finish:
push r8
mov eax, 0x811c9dc5
hash:
xor al, [r8]
imul eax, eax, 0x1000193
inc r8
cmp r8, rdi
jb hash
shl rax, 32
mov ecx, 8
call digit
mov word ptr [rdi], 0x0a21
pop r8
# A warm reset can lose dirty lines even before xreport's reset hook.
# Flush only this row and loader magic on CPUs advertising 64-byte CLFLUSH.
push rbx
mov eax, 1
cpuid
test edx, 0x80000
jz unflushed
cmp bh, 8
jne unflushed
mfence
clflush [r11 + 0x6000000]
and r8, -64
add rdi, 2
flush:
clflush [r8]
add r8, 64
cmp r8, rdi
jb flush
mfence
unflushed:
pop rbx
ret
