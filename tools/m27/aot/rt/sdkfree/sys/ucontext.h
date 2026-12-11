/* Darwin x86_64 ABI: ucontext_t and struct mcontext64, as handed to a SA_SIGINFO handler.
 *   ucontext_t   { int uc_onstack@0; sigset_t uc_sigmask@4; stack_t uc_stack@8; ucontext_t *uc_link@32;
 *                  size_t uc_mcsize@40; mcontext_t uc_mcontext@48 }                   56 bytes
 *   mcontext64   { x86_exception_state64 __es@0 (16); x86_thread_state64 __ss@16 (168); x86_float_state64 __fs@184 (524) }
 *   x86_thread_state64: rax rbx rcx rdx rdi rsi rbp rsp r8..r15 rip rflags cs fs gs, 21 x u64 */
#include "../signal.h"
#ifndef SDKFREE_SYS_UCONTEXT_H
#define SDKFREE_SYS_UCONTEXT_H
typedef struct {
    uint64_t __rax, __rbx, __rcx, __rdx, __rdi, __rsi, __rbp, __rsp;
    uint64_t __r8, __r9, __r10, __r11, __r12, __r13, __r14, __r15;
    uint64_t __rip, __rflags, __cs, __fs, __gs;
} _STRUCT_X86_THREAD_STATE64;
typedef _STRUCT_X86_THREAD_STATE64 x86_thread_state64_t;
struct __darwin_mcontext64 {
    struct { uint16_t __trapno; uint16_t __cpu; uint32_t __err; uint64_t __faultvaddr; } __es;
    _STRUCT_X86_THREAD_STATE64 __ss;
    char __fs[524]; /* x86_float_state64, not used */
};
typedef struct __darwin_mcontext64 *mcontext_t;
typedef struct __darwin_ucontext {
    int uc_onstack;
    sigset_t uc_sigmask;
    stack_t uc_stack;
    struct __darwin_ucontext *uc_link;
    size_t uc_mcsize;
    mcontext_t uc_mcontext;
} ucontext_t;
#endif
