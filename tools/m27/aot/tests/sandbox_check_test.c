// libsandbox's variadic checks, as launchd uses them for every bootstrap lookup and registration:
// sandbox_check_by_audit_token(audit_token_t, op, filter type, filter argument) takes the 32-byte token by
// reference on arm64 and as a stack copy on x86_64, and the filter argument is a variadic arm64 stack slot.
// An unsandboxed process is allowed everything, so every line must print 0 (the garbage the generic bridge
// passed made launchd deny every lookup). Build:
// clang -arch arm64e -O2 tests/sandbox_check_test.c -o /tmp/sct; m27aot /tmp/sct -o /tmp/sct.x86 --work /tmp/sct.work
#include <mach/mach.h>
#include <stdio.h>
#include <unistd.h>

extern int sandbox_check(pid_t pid, const char *operation, int type, ...);
extern int sandbox_check_by_audit_token(audit_token_t au, const char *operation, int type, ...);

int main(void) {
  audit_token_t at;
  mach_msg_type_number_t n = TASK_AUDIT_TOKEN_COUNT;
  if (task_info(mach_task_self(), TASK_AUDIT_TOKEN, (task_info_t)&at, &n)) return 1;
  printf("by_token lookup %d\n", sandbox_check_by_audit_token(at, "mach-lookup", 2, "com.apple.logd"));
  printf("by_token register %d\n", sandbox_check_by_audit_token(at, "mach-register", 2, "com.apple.logd"));
  printf("by_token xpc %d\n", sandbox_check_by_audit_token(at, "mach-lookup", 0xc, "com.apple.logd"));
  printf("by_pid lookup %d\n", sandbox_check(getpid(), "mach-lookup", 2, "com.apple.logd"));
  printf("by_pid register %d\n", sandbox_check(getpid(), "mach-register", 2, "com.apple.logd"));
  return 0;
}
