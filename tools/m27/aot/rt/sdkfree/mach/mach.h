/* Mach: ports are unsigned ints, kern_return_t int. x86_THREAD_STATE64 flavor is 4 and its count is
 * sizeof(x86_thread_state64_t)/4 = 42. */
#include "../sys/ucontext.h"
#ifndef SDKFREE_MACH_MACH_H
#define SDKFREE_MACH_MACH_H
typedef unsigned int mach_port_t;
typedef int kern_return_t;
typedef unsigned int natural_t;
typedef natural_t mach_msg_type_number_t;
typedef natural_t *thread_state_t;
typedef int thread_state_flavor_t;
typedef unsigned long vm_size_t;
typedef unsigned long vm_address_t;
typedef mach_port_t thread_act_t;
typedef thread_act_t *thread_act_array_t;
#define KERN_SUCCESS 0
#define KERN_INVALID_ARGUMENT 4
#define x86_THREAD_STATE64 4
#define x86_THREAD_STATE64_COUNT ((mach_msg_type_number_t)(sizeof(x86_thread_state64_t) / sizeof(int)))
extern mach_port_t mach_task_self_;
#define mach_task_self() mach_task_self_
mach_port_t mach_thread_self(void);
kern_return_t task_threads(mach_port_t, thread_act_array_t *, mach_msg_type_number_t *);
kern_return_t mach_port_deallocate(mach_port_t, mach_port_t);
kern_return_t vm_deallocate(mach_port_t, vm_address_t, vm_size_t);
kern_return_t thread_suspend(mach_port_t);
kern_return_t thread_resume(mach_port_t);
kern_return_t thread_get_state(mach_port_t, thread_state_flavor_t, thread_state_t, mach_msg_type_number_t *);
kern_return_t task_threads(mach_port_t, thread_act_array_t *, mach_msg_type_number_t *);
kern_return_t mach_port_deallocate(mach_port_t, mach_port_t);
kern_return_t vm_deallocate(mach_port_t, vm_address_t, vm_size_t);
kern_return_t vm_read_overwrite(mach_port_t, vm_address_t, vm_size_t, vm_address_t, vm_size_t *);
#endif
