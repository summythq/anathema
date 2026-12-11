// lwcrtest: does the guest answer AMFI's launch-constraint match (__mac_syscall("AMFI", 0x66))?
// Calls libxpc's amfi_launch_constraint_matches_process directly, then builds an XPC peer requirement the way
// Dock's XPCPeerRequirement.hasEntitlement does.
#include <stdio.h>
#include <string.h>
#include <mach/mach.h>
#include <xpc/xpc.h>
typedef struct { unsigned error_code; char msg[0x400]; } amfi_cm_result;
extern int amfi_launch_constraint_matches_process(const void *, size_t, amfi_cm_result *, audit_token_t);
int main(void) {
    audit_token_t tok; mach_msg_type_number_t n = TASK_AUDIT_TOKEN_COUNT;
    task_info(mach_task_self(), TASK_AUDIT_TOKEN, (task_info_t)&tok, &n);
    const unsigned char lwcr[] = {0x70, 0x00}; // empty DER dict
    amfi_cm_result r; memset(&r, 0, sizeof r); r.error_code = 0xabcd;
    int m = amfi_launch_constraint_matches_process(lwcr, sizeof lwcr, &r, tok);
    printf("lwcrtest: matches=%d error_code=%#x msg=%.60s\n", m, r.error_code, r.msg);
    fflush(stdout);
    xpc_rich_error_t err = NULL; xpc_peer_requirement_t req = xpc_peer_requirement_create_entitlement_exists("com.apple.private.dock.spotlight", &err);
    printf("lwcrtest: peer requirement %p err %p\n", (void *)req, (void *)err);
    return 0;
}
