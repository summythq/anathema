	.text
Lcave:
	cmpl	$0x67, %r15d
	jne	back
	cmpl	$0x49464d41, -0x50(%rbp)
	jne	back
	cmpb	$0, -0x4c(%rbp)
	jne	back
	movq	-0x58(%rbp), %rax
	cmpl	$0x66, 8(%rax)
	jne	back
	movq	0x10(%rax), %rdi
	addq	$0x30, %rdi
	subq	$0x10, %rsp
	movq	%rsp, %rsi
	movl	$8, %edx
	.byte	0xe8
Lr_copyin:
	.long	0
	testl	%eax, %eax
	jne	out
	movl	$0, 8(%rsp)
	leaq	8(%rsp), %rdi
	movq	(%rsp), %rsi
	movl	$4, %edx
	.byte	0xe8
Lr_copyout:
	.long	0
	testl	%eax, %eax
	jne	out
	xorl	%r15d, %r15d
out:
	addq	$0x10, %rsp
back:
	.byte	0x48, 0x8d, 0x05
Lr_guard:
	.long	0
	.byte	0xe9
Lr_ret:
	.long	0
Lend:
