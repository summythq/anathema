#include "mach.h"
#ifndef SDKFREE_MACH_VM_H
#define SDKFREE_MACH_VM_H
typedef uint64_t mach_vm_address_t;
typedef uint64_t mach_vm_size_t;
kern_return_t mach_vm_read_overwrite(mach_port_t, mach_vm_address_t, mach_vm_size_t, mach_vm_address_t, mach_vm_size_t *);
#endif
