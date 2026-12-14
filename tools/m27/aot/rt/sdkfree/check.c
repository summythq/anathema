/* Layout and constant check for rt/sdkfree. The same translation unit must compile twice:
 *   clang -target x86_64-apple-macos14.0 -fsyntax-only check.c                        (the macOS SDK)
 *   clang -target x86_64-apple-macos14.0 -fsyntax-only -nostdinc -isystem <clang resource include> \
 *         -isystem rt/sdkfree check.c                                                  (these headers)
 * Passing the first proves the expected numbers below are what Darwin uses; passing the second proves
 * the sdkfree headers agree. (tools/check-sdkfree.sh runs both.) */
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <pthread.h>
#include <signal.h>
#include <sys/ucontext.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <fcntl.h>
#include <unistd.h>
#include <dlfcn.h>
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <mach-o/getsect.h>
#include <pthread/introspection.h>

#define SZ(t, n) _Static_assert(sizeof(t) == n, "sizeof " #t)
#define OFF(t, f, n) _Static_assert(offsetof(t, f) == n, "offsetof " #t "." #f)
#define EQ(a, b) _Static_assert((a) == (b), #a)

SZ(size_t, 8); SZ(off_t, 8); SZ(pid_t, 4); SZ(uid_t, 4); SZ(id_t, 4); SZ(useconds_t, 4);
SZ(pthread_t, 8); SZ(pthread_key_t, 8); SZ(pthread_once_t, 16); SZ(pthread_mutex_t, 64); SZ(pthread_attr_t, 64);
OFF(pthread_once_t, __sig, 0); OFF(pthread_mutex_t, __sig, 0);
SZ(sigset_t, 4); SZ(stack_t, 24); SZ(siginfo_t, 104); SZ(struct sigaction, 16);
OFF(stack_t, ss_sp, 0); OFF(stack_t, ss_size, 8); OFF(stack_t, ss_flags, 16);
OFF(siginfo_t, si_signo, 0); OFF(siginfo_t, si_code, 8); OFF(siginfo_t, si_addr, 24);
OFF(struct sigaction, sa_mask, 8); OFF(struct sigaction, sa_flags, 12);
SZ(ucontext_t, 56); OFF(ucontext_t, uc_onstack, 0); OFF(ucontext_t, uc_sigmask, 4); OFF(ucontext_t, uc_stack, 8);
OFF(ucontext_t, uc_link, 32); OFF(ucontext_t, uc_mcsize, 40); OFF(ucontext_t, uc_mcontext, 48);
SZ(struct __darwin_mcontext64, 712);
OFF(struct __darwin_mcontext64, __ss, 16); OFF(struct __darwin_mcontext64, __fs, 184);
SZ(_STRUCT_X86_THREAD_STATE64, 168);
OFF(_STRUCT_X86_THREAD_STATE64, __rax, 0); OFF(_STRUCT_X86_THREAD_STATE64, __rbx, 8);
OFF(_STRUCT_X86_THREAD_STATE64, __rcx, 16); OFF(_STRUCT_X86_THREAD_STATE64, __rdx, 24);
OFF(_STRUCT_X86_THREAD_STATE64, __rdi, 32); OFF(_STRUCT_X86_THREAD_STATE64, __rsi, 40);
OFF(_STRUCT_X86_THREAD_STATE64, __rbp, 48); OFF(_STRUCT_X86_THREAD_STATE64, __rsp, 56);
OFF(_STRUCT_X86_THREAD_STATE64, __r8, 64); OFF(_STRUCT_X86_THREAD_STATE64, __r15, 120);
OFF(_STRUCT_X86_THREAD_STATE64, __rip, 128); OFF(_STRUCT_X86_THREAD_STATE64, __rflags, 136);
OFF(_STRUCT_X86_THREAD_STATE64, __cs, 144); OFF(_STRUCT_X86_THREAD_STATE64, __fs, 152); OFF(_STRUCT_X86_THREAD_STATE64, __gs, 160);
SZ(Dl_info, 32); OFF(Dl_info, dli_fname, 0); OFF(Dl_info, dli_fbase, 8); OFF(Dl_info, dli_sname, 16); OFF(Dl_info, dli_saddr, 24);
SZ(struct mach_header_64, 32); OFF(struct mach_header_64, ncmds, 16); OFF(struct mach_header_64, flags, 24); OFF(struct mach_header_64, reserved, 28);
SZ(mach_port_t, 4); SZ(kern_return_t, 4); SZ(mach_msg_type_number_t, 4); SZ(vm_size_t, 8); SZ(vm_address_t, 8);
SZ(mach_vm_address_t, 8); SZ(mach_vm_size_t, 8);

EQ(SIGILL, 4); EQ(SIGTRAP, 5); EQ(SIGABRT, 6); EQ(SIGBUS, 10); EQ(SIGSEGV, 11);
EQ(SA_ONSTACK, 1); EQ(SA_RESETHAND, 4); EQ(SA_SIGINFO, 0x40); EQ(SS_DISABLE, 4);
EQ(PROT_NONE, 0); EQ(PROT_READ, 1); EQ(PROT_WRITE, 2); EQ(PROT_EXEC, 4);
EQ(MAP_PRIVATE, 2); EQ(MAP_FIXED, 0x10); EQ(MAP_ANON, 0x1000); EQ((long)MAP_FAILED, -1);
EQ(O_RDONLY, 0); EQ(O_WRONLY, 1); EQ(O_RDWR, 2); EQ(O_APPEND, 8); EQ(O_CREAT, 0x200); EQ(F_OK, 0);
EQ(O_NOCTTY, 0x20000); EQ(O_NOFOLLOW, 0x100); EQ(O_CLOEXEC, 0x1000000); EQ(F_GETPATH, 50); EQ(F_DUPFD_CLOEXEC, 67);
EQ(PRIO_PROCESS, 0); EQ(KERN_SUCCESS, 0); EQ(x86_THREAD_STATE64, 4); EQ(x86_THREAD_STATE64_COUNT, 42);
EQ(RTLD_LAZY, 1); EQ(RTLD_NOW, 2); EQ(RTLD_NOLOAD, 0x10); EQ((long)RTLD_DEFAULT, -2);
EQ(PTHREAD_INTROSPECTION_THREAD_CREATE, 1); EQ(PTHREAD_INTROSPECTION_THREAD_START, 2);
EQ(PTHREAD_INTROSPECTION_THREAD_TERMINATE, 3); EQ(PTHREAD_INTROSPECTION_THREAD_DESTROY, 4);
/* initializer values: the first word is the signature libpthread checks */
static const pthread_once_t once = PTHREAD_ONCE_INIT;
static pthread_mutex_t mtx = PTHREAD_MUTEX_INITIALIZER;
EQ(__builtin_constant_p(1), 1);
int check_sigs(void) { return once.__sig == 0x30B1BCBA && mtx.__sig == 0x32AAABA7; }
