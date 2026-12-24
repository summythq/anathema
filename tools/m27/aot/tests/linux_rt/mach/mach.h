/* Stands in for the macOS headers when a test compiles the files of rt/ on Linux. Only what they mention; the functions
 * are for the test to define if what it runs gets there (-Wl,--unresolved-symbols=ignore-all for the others). */
#pragma once
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdint.h>
#include <ucontext.h>

typedef uint32_t mach_port_t, thread_act_t, mach_msg_type_number_t;
typedef uint64_t mach_vm_address_t, mach_vm_size_t;
typedef unsigned long vm_address_t, vm_size_t;
typedef thread_act_t *thread_act_array_t;
typedef uint32_t *thread_state_t;
typedef struct {
    uint64_t __rax, __rbx, __rcx, __rdx, __rdi, __rsi, __rbp, __rsp, __r8, __r9, __r10, __r11, __r12, __r13, __r14, __r15, __rip, __rflags, __cs, __fs, __gs;
} x86_thread_state64_t;
#define _STRUCT_X86_THREAD_STATE64 x86_thread_state64_t
#define x86_THREAD_STATE64 4
#define x86_THREAD_STATE64_COUNT 42
#define KERN_SUCCESS 0
#define KERN_INVALID_ARGUMENT 4
typedef int kern_return_t;
#define F_GETPATH 50
mach_port_t mach_task_self(void), mach_thread_self(void), pthread_mach_thread_np(pthread_t);
int mach_vm_read_overwrite(mach_port_t, mach_vm_address_t, mach_vm_size_t, mach_vm_address_t, mach_vm_size_t *);
int vm_read_overwrite(mach_port_t, vm_address_t, vm_size_t, vm_address_t, vm_size_t *), vm_deallocate(mach_port_t, vm_address_t, vm_size_t);
int thread_get_state(thread_act_t, int, thread_state_t, mach_msg_type_number_t *), thread_suspend(thread_act_t), thread_resume(thread_act_t);
int task_threads(mach_port_t, thread_act_array_t *, mach_msg_type_number_t *), mach_port_deallocate(mach_port_t, mach_port_t);
uint64_t mach_absolute_time(void);
void *pthread_get_stackaddr_np(pthread_t);
size_t pthread_get_stacksize_np(pthread_t);
pthread_t pthread_from_mach_thread_np(mach_port_t);
int pthread_threadid_np(pthread_t, uint64_t *), pthread_main_np(void);

struct mach_header { int x; };
struct mach_header_64 { int x; };
uint32_t _dyld_image_count(void);
const struct mach_header *_dyld_get_image_header(uint32_t);
const char *_dyld_get_image_name(uint32_t);
uint8_t *getsectiondata(const struct mach_header_64 *, const char *, const char *, unsigned long *);

typedef void (*pthread_introspection_hook_t)(unsigned int, pthread_t, void *, size_t);
pthread_introspection_hook_t pthread_introspection_hook_install(pthread_introspection_hook_t);
enum { PTHREAD_INTROSPECTION_THREAD_START = 2, PTHREAD_INTROSPECTION_THREAD_TERMINATE = 3 };

/* a signal set is an int there, and the thread state hangs on a pointer */
typedef struct {
    struct { struct { uint16_t __trapno, __cpu; uint32_t __err; uint64_t __faultvaddr; } __es; x86_thread_state64_t __ss; struct { uint8_t __pad[512]; } __fs; } *uc_mcontext;
    uint32_t uc_sigmask;
    uint64_t uc_mcsize;
} darwin_ucontext_t;
#define ucontext_t darwin_ucontext_t
#define sigset_t uint32_t
