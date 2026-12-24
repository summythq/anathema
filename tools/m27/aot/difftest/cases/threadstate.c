// difftest: flags=-O1
// E6: thread_get_state/thread_set_state with arm64's flavors, and task_info flavors that differ (E10). (The page size
// is not compared: 4096 under Rosetta. Nor is the pc, an address in the translated code.)
#include <mach/mach.h>
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
static volatile unsigned long go, tick;
__attribute__((noinline)) static void spin(void) { while (!go) __asm__ volatile("mov x27, #0x2727\n add %0, %0, #1" : "+r"(tick) : : "x27"); }
static void *body(void *p) { spin(); return 0; }
int main(void) {
  pthread_t t; pthread_create(&t, 0, body, 0); usleep(20000);
  mach_port_t th = pthread_mach_thread_np(t);
  printf("suspend %d\n", thread_suspend(th));
  arm_thread_state64_t s; memset(&s, 0, sizeof s); mach_msg_type_number_t n = ARM_THREAD_STATE64_COUNT;
  int r = thread_get_state(th, ARM_THREAD_STATE64, (thread_state_t)&s, &n);
  unsigned long pc = __darwin_arm_thread_state64_get_pc(s), sp = __darwin_arm_thread_state64_get_sp(s);
  char *top = pthread_get_stackaddr_np(t); size_t sz = pthread_get_stacksize_np(t);
  printf("get %d count %d of %d pc %d sp in stack %d\n", r, n, (int)ARM_THREAD_STATE64_COUNT, pc != 0, (char *)sp <= top && (char *)sp > top - sz);
  arm_unified_thread_state_t u; memset(&u, 0, sizeof u); n = ARM_UNIFIED_THREAD_STATE_COUNT;
  r = thread_get_state(th, ARM_THREAD_STATE, (thread_state_t)&u, &n); printf("unified %d count %d flavor %d\n", r, n, u.ash.flavor);
  arm_neon_state64_t v; n = ARM_NEON_STATE64_COUNT; r = thread_get_state(th, ARM_NEON_STATE64, (thread_state_t)&v, &n); printf("neon %d count %d\n", r, n);
  arm_exception_state64_t e; n = ARM_EXCEPTION_STATE64_COUNT; r = thread_get_state(th, ARM_EXCEPTION_STATE64, (thread_state_t)&e, &n); printf("exception %d count %d\n", r, n);
  printf("resume %d\n", thread_resume(th)); go = 1; pthread_join(t, 0);
  task_power_info_v2_data_t p; n = TASK_POWER_INFO_V2_COUNT; r = task_info(mach_task_self(), TASK_POWER_INFO_V2, (task_info_t)&p, &n); printf("power %d count %d\n", r, n);
  struct task_basic_info_64 b; n = TASK_BASIC_INFO_64_COUNT; r = task_info(mach_task_self(), TASK_BASIC_INFO_64, (task_info_t)&b, &n); printf("basic64 %d count %d rss %d\n", r, n, b.resident_size > 100000 && b.resident_size < 1L << 34);
  mach_task_basic_info_data_t mb; n = MACH_TASK_BASIC_INFO_COUNT; r = task_info(mach_task_self(), MACH_TASK_BASIC_INFO, (task_info_t)&mb, &n); printf("mach basic %d count %d\n", r, n);
  task_vm_info_data_t vi; n = TASK_VM_INFO_COUNT; r = task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&vi, &n); printf("vm %d foot %d\n", r, vi.phys_footprint > 10000);
}
