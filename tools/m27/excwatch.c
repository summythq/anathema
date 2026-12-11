// excwatch: wait for a process (by path substring) that someone else spawns, e.g. an XPC service or app extension
// launchd starts, take its task port and put a Mach exception port on it, then print where it dies (see exccatch.c).
// Derived from exccatch.c (report() is the same).
// The m27 VM writes no crash reports, so a process that dies with SIGILL/SIGSEGV leaves nothing behind.
// exccatch catches EXC_BAD_INSTRUCTION / EXC_BAD_ACCESS / EXC_ARITHMETIC / EXC_CRASH / EXC_BREAKPOINT
// before the signal, prints rip, the shared cache slide (unslid rip = rip - slide, look it up in the
// extracted x86 cache), the bytes at rip and a frame-pointer backtrace, then lets the process die.
//
// build: same mig step as exccatch, then clang -arch x86_64 -mmacosx-version-min=13.0 -O1 -o excwatch excwatch.c mach_excServer.c
// usage: excwatch [-t SECS] [-n CATCHES] PATH_SUBSTRING   (run as root)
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
#include <libproc.h>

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
    {   // load address of the main executable (first image dyld lists), for crashes outside the shared cache
        struct task_dyld_info di; mach_msg_type_number_t c = TASK_DYLD_INFO_COUNT;
        struct dyld_all_image_infos ai; struct dyld_image_info ii;
        if (task_info(t, TASK_DYLD_INFO, (task_info_t)&di, &c) == KERN_SUCCESS && rd(t, di.all_image_info_addr, &ai, sizeof ai)
            && ai.infoArrayCount && ai.infoArray && rd(t, (uint64_t)ai.infoArray, &ii, sizeof ii))
            printf("exccatch: main image at %#llx (rip - this + 0x100000000 = address in the binary)\n", (unsigned long long)ii.imageLoadAddress);
    }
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
    int secs = 300, want = 3, a = 1;
    while (a + 1 < argc && argv[a][0] == '-') {
        if (!strcmp(argv[a], "-t")) secs = atoi(argv[a + 1]);
        else if (!strcmp(argv[a], "-n")) want = atoi(argv[a + 1]);
        a += 2;
    }
    if (a >= argc) { fprintf(stderr, "usage: excwatch [-t SECS] [-n CATCHES] PATH_SUBSTRING\n"); return 2; }
    const char *needle = argv[a];
    mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE, &g_port);
    mach_port_insert_right(mach_task_self(), g_port, g_port, MACH_MSG_TYPE_MAKE_SEND);
    pthread_t t;
    pthread_create(&t, NULL, server, NULL);
    alarm(secs);
    static pid_t seen[4096];
    int nseen = 0, got = 0;
    while (got < want) {
        pid_t pids[4096];
        int n = proc_listallpids(pids, sizeof pids);
        for (int i = 0; i < n; i++) {
            pid_t p = pids[i];
            int dup = 0;
            for (int j = 0; j < nseen; j++) if (seen[j] == p) { dup = 1; break; }
            if (dup || p <= 1) continue;
            char path[PROC_PIDPATHINFO_MAXSIZE];
            if (proc_pidpath(p, path, sizeof path) <= 0 || !strstr(path, needle)) continue;
            if (nseen < 4096) seen[nseen++] = p;
            task_t task;
            kern_return_t kr = task_for_pid(mach_task_self(), p, &task);
            if (kr != KERN_SUCCESS) { printf("excwatch: pid %d task_for_pid %d\n", p, kr); fflush(stdout); continue; }
            kr = task_set_exception_ports(task, EXC_MASK_BAD_INSTRUCTION | EXC_MASK_BAD_ACCESS | EXC_MASK_ARITHMETIC | EXC_MASK_CRASH | EXC_MASK_BREAKPOINT,
                                          g_port, EXCEPTION_DEFAULT | MACH_EXCEPTION_CODES, THREAD_STATE_NONE);
            printf("excwatch: pid %d %s ports %d\n", p, path, kr);
            fflush(stdout);
            got++;
        }
        usleep(2000);
    }
    sleep(20);  // let the last one die and be reported
    return 0;
}
