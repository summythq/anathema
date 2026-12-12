// mach_vm_map takes 11 arguments; the last three (vm_prot_t, vm_prot_t, vm_inherit_t) are 4-byte ints that Apple arm64
// packs on the stack 4 bytes apart, where x86_64 wants one 8-byte slot each. The generic bridge copied whole words, so the
// x86 callee read the maximum protection from the inheritance and a stale slot as the inheritance: logd could not map its
// firehose buffers (KERN_INVALID_ARGUMENT) and exited. Every "map" line must print 0. Build:
// clang -arch arm64e -O2 tests/mach_vm_map_test.c -o /tmp/mvm; m27aot /tmp/mvm -o /tmp/mvm.x86 --work /tmp/mvm.work
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <stdio.h>
#include <string.h>

int main(void) {
  setvbuf(stdout, NULL, _IONBF, 0);
  mach_vm_address_t a = 0;
  kern_return_t kr = mach_vm_map(mach_task_self(), &a, 0x4000, 0, VM_FLAGS_ANYWHERE, MACH_PORT_NULL, 0, FALSE,
                                 VM_PROT_READ | VM_PROT_WRITE, VM_PROT_ALL, VM_INHERIT_DEFAULT);
  printf("anonymous map %d\n", kr);
  if (kr) return 1;
  strcpy((char *)a, "firehose");
  // the same pages through a memory entry, as logd maps a client's buffer
  memory_object_size_t sz = 0x4000;
  mach_port_t entry = MACH_PORT_NULL;
  kr = mach_make_memory_entry_64(mach_task_self(), &sz, a, VM_PROT_READ | VM_PROT_WRITE, &entry, MACH_PORT_NULL);
  printf("entry %d\n", kr);
  if (kr) return 1;
  mach_vm_address_t b = 0;
  kr = mach_vm_map(mach_task_self(), &b, sz, 0, VM_FLAGS_ANYWHERE, entry, 0, FALSE, VM_PROT_READ | VM_PROT_WRITE,
                   VM_PROT_READ | VM_PROT_WRITE, VM_INHERIT_NONE);
  printf("entry map %d %s\n", kr, kr ? "" : (char *)b);
  // read-only mapping of the entry, maximum protection narrower than the default
  mach_vm_address_t c = 0;
  kr = mach_vm_map(mach_task_self(), &c, sz, 0, VM_FLAGS_ANYWHERE, entry, 0, FALSE, VM_PROT_READ, VM_PROT_READ,
                   VM_INHERIT_COPY);
  printf("read-only map %d\n", kr);
  return 0;
}
