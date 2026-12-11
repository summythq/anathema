// exccatch: run a program with a Mach exception port on its crash exceptions and print where it died.
// The m27 VM writes no crash reports, so a process that dies with SIGILL/SIGSEGV leaves nothing behind.
// exccatch catches EXC_BAD_INSTRUCTION / EXC_BAD_ACCESS / EXC_ARITHMETIC / EXC_CRASH / EXC_BREAKPOINT
// before the signal, prints rip, the shared cache slide (unslid rip = rip - slide, look it up in the
// extracted x86 cache), the bytes at rip and a frame-pointer backtrace, then lets the process die.
//
// build: clang -arch x86_64 -mmacosx-version-min=13.0 -O1 -o exccatch exccatch.c
// usage: exccatch [-t SECS] PROGRAM [ARGS...]
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <mach-o/dyld_images.h>
#include <spawn.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>
#include <pthread.h>

extern char **environ;
extern boolean_t mach_exc_server(mach_msg_header_t *, mach_msg_header_t *);

static task_t g_task = MACH_PORT_NULL;

static int rd(task_t t, uint64_t a, void *buf, size_t n) {
    mach_vm_size_t got = 0;
    return mach_vm_read_overwrite(t, a, n, (mach_vm_address_t)buf, &got) == KERN_SUCCESS && got == n;
}

static uint64_t cache_slide(task_t t) {
    struct task_dyld_info di;
    mach_msg_type_number_t c = TASK_DYLD_INFO_COUNT;
    if (task_info(t, TASK_DYLD_INFO, (task_info_t)&di, &c) != KERN_SUCCESS || !di.all_image_info_addr) return 0;
    struct dyld_all_image_infos ai;
    if (!rd(t, di.all_image_info_addr, &ai, sizeof ai)) return 0;
    return ai.sharedCacheSlide;
}

static void report(task_t t, thread_t th, exception_type_t exc, mach_exception_data_t code, mach_msg_type_number_t nc) {
    x86_thread_state64_t st;
    mach_msg_type_number_t sc = x86_THREAD_STATE64_COUNT;
    printf("exccatch: exception %d codes", exc);
    for (unsigned i = 0; i < nc; i++) printf(" %#llx", (unsigned long long)code[i]);
    printf("\n");
    if (thread_get_state(th, x86_THREAD_STATE64, (thread_state_t)&st, &sc) != KERN_SUCCESS) { printf("exccatch: no state\n"); return; }
    uint64_t slide = cache_slide(t);
    printf("exccatch: rip %#llx unslid %#llx slide %#llx rsp %#llx rbp %#llx\n", st.__rip, st.__rip - slide, slide, st.__rsp, st.__rbp);
    printf("exccatch: rax %#llx rbx %#llx rcx %#llx rdx %#llx rdi %#llx rsi %#llx\n", st.__rax, st.__rbx, st.__rcx, st.__rdx, st.__rdi, st.__rsi);
    unsigned char b[16];
    if (rd(t, st.__rip, b, sizeof b)) {
        printf("exccatch: bytes");
        for (int i = 0; i < 16; i++) printf(" %02x", b[i]);
        printf("\n");
    }
    uint64_t fp = st.__rbp;
    for (int i = 0; i < 24 && fp; i++) {
        uint64_t fr[2];
        if (!rd(t, fp, fr, sizeof fr)) break;
        if (!fr[1]) break;
        printf("exccatch: #%d %#llx unslid %#llx\n", i, fr[1], fr[1] - slide);
        if (fr[0] <= fp) break;
        fp = fr[0];
    }
    fflush(stdout);
}

kern_return_t catch_mach_exception_raise(mach_port_t p, mach_port_t th, mach_port_t task, exception_type_t exc,
                                         mach_exception_data_t code, mach_msg_type_number_t nc) {
    report(task, th, exc, code, nc);
    return KERN_FAILURE;  // not handled: the kernel goes on and delivers the signal
}
kern_return_t catch_mach_exception_raise_state(mach_port_t p, exception_type_t e, const mach_exception_data_t c,
        mach_msg_type_number_t n, int *f, const thread_state_t is, mach_msg_type_number_t ic, thread_state_t os,
        mach_msg_type_number_t *oc) { return KERN_FAILURE; }
kern_return_t catch_mach_exception_raise_state_identity(mach_port_t p, mach_port_t th, mach_port_t t, exception_type_t e,
        mach_exception_data_t c, mach_msg_type_number_t n, int *f, thread_state_t is, mach_msg_type_number_t ic,
        thread_state_t os, mach_msg_type_number_t *oc) { return KERN_FAILURE; }

static mach_port_t g_port;
static void *server(void *x) { mach_msg_server(mach_exc_server, 4096, g_port, 0); return NULL; }

int main(int argc, char **argv) {
    int secs = 30, a = 1;
    if (argc > 2 && !strcmp(argv[1], "-t")) { secs = atoi(argv[2]); a = 3; }
    if (a >= argc) { fprintf(stderr, "usage: exccatch [-t SECS] PROGRAM [ARGS...]\n"); return 2; }
    mach_port_t port;
    mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE, &port);
    mach_port_insert_right(mach_task_self(), port, port, MACH_MSG_TYPE_MAKE_SEND);
    posix_spawnattr_t at;
    posix_spawnattr_init(&at);
    exception_mask_t mask = EXC_MASK_BAD_INSTRUCTION | EXC_MASK_BAD_ACCESS | EXC_MASK_ARITHMETIC | EXC_MASK_CRASH | EXC_MASK_BREAKPOINT;
    posix_spawnattr_setexceptionports_np(&at, mask, port, EXCEPTION_DEFAULT | MACH_EXCEPTION_CODES, THREAD_STATE_NONE);
    pid_t pid;
    int e = posix_spawn(&pid, argv[a], NULL, &at, argv + a, environ);
    if (e) { printf("exccatch: spawn %s failed: %s\n", argv[a], strerror(e)); return 1; }
    printf("exccatch: pid %d %s\n", pid, argv[a]);
    fflush(stdout);
    g_port = port;
    pthread_t t;
    pthread_create(&t, NULL, server, NULL);
    alarm(secs);  // SIGALRM ends exccatch if the program hangs; the program keeps running
    int status;
    if (waitpid(pid, &status, 0) != pid) return 1;
    usleep(200000);
    if (WIFSIGNALED(status)) printf("exccatch: signal %d\n", WTERMSIG(status));
    else printf("exccatch: exit %d\n", WEXITSTATUS(status));
    (void)g_task;
    return 0;
}
