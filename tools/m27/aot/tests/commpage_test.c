// The arm64 comm page is read at fixed addresses: xpcproxy (read-only page +0x84), mds (memory pressure, +0x30) and
// logd, diagnosticd, log (ATM diagnostic config, +0x104) all do `mov x8, #0xfffff0000; movk x8, #off; ldr w8, [x8]`. Those
// addresses are not mapped in an x86_64 process (the fault was `signal 11 ... addr 0xfffff4084` in every xpcproxy), whose
// comm page is at 0x7fffffe00000 with its own layout. The translated binary must print what the arm64 one does. Build:
// clang -arch arm64e -O2 tests/commpage_test.c -o /tmp/cpt; m27aot /tmp/cpt -o /tmp/cpt.x86 --work /tmp/cpt.work
// then compare `/tmp/cpt` with `arch -x86_64 /tmp/cpt.x86` (equal on a retail arm64 Mac that is not under memory pressure)
#include <stdint.h>
#include <stdio.h>

// one field per function, as in the system binaries (a shared base would make clang address the second field as
// base+offset, which m27aot leaves alone with a warning)
#define CP32(name, addr) __attribute__((noinline)) static uint32_t name(void) { return *(volatile uint32_t *)(uintptr_t)(addr); }
CP32(memory_pressure, 0xfffffc030ull)   // _COMM_PAGE_MEMORY_PRESSURE
CP32(atm_config, 0xfffffc104ull)        // _COMM_PAGE_ATM_DIAGNOSTIC_CONFIG
CP32(dev_firm, 0xfffff4084ull)          // read-only page: 0 unless dev-fused firmware

int main(void) {
  printf("pressure %s\n", memory_pressure() <= 100 ? "ok" : "no level"); // moves with the machine's load
  printf("atm_diagnostic_config 0x%08x\n", atm_config());
  printf("dev_firm %u\n", dev_firm());
  // other constants in the same range are masks, not addresses
  volatile uint64_t m = 0xffffffffaull;
  printf("mask 0x%llx\n", (unsigned long long)(m & 0xfffffffffull));
  return 0;
}
