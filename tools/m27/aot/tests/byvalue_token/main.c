/* rt/aot_abi.c itself, compiled for Linux, between a made-up arm caller and native x86_64 functions of the shapes the
 * C signatures in argv describe (bridge.rs CSIGS; bridge::token_marshal_tests passes them): an audit_token_t by value
 * first and last (a pointer in a register on arm64, a copy on the x86_64 stack), and libbsm's pid and session id packed
 * into one arm64 stack word. */
#include "aot_abi.c"
#include <stdarg.h>

typedef struct { u32 val[8]; } tok_t;
static int failed;
static void check(const char *what, int ok) { printf("%s %s\n", ok ? "ok  " : "FAIL", what); failed |= !ok; }

/* ---- the rest of the runtime (as tests/array_args/main.c) */
char __aot_img[1];
void *_NSConcreteGlobalBlock[32];
static u8 mem[CPU_PRE + sizeof(cpu_t)] __attribute__((aligned(64)));
static u64 armstack[4096] __attribute__((aligned(16)));
cpu_t *aot_cpu(void) { return (cpu_t *)(mem + CPU_PRE); }
void aot_err(const char *f, ...) { va_list a; va_start(a, f); vprintf(f, a); va_end(a); }
int aot_find_fn(u64 pc, void (**fn)(cpu_t *, u32), u32 *entry) { return 0; }
int aot_is_entry(u64 t) { return 0; }
int aot_is_go(void) { return 0; }
void aot_go_leave(cpu_t *c) {}
void aot_call_vaint(cpu_t *c, u64 t, u32 n) { abort(); }
mach_port_t mach_task_self(void) { return 0; }
int mach_vm_read_overwrite(mach_port_t t, mach_vm_address_t a, mach_vm_size_t n, mach_vm_address_t d, mach_vm_size_t *g) { memcpy((void *)d, (void *)a, n); *g = n; return 0; }
void *_Block_copy(const void *b) { return (void *)b; }
u64 object_getClass(u64 o) { return o; }
u64 class_getSuperclass(u64 c) { return c; }
void *class_getInstanceMethod(u64 c, u64 sel) { return 0; }
const char *method_getTypeEncoding(void *m) { return ""; }
const char *sel_getName(u64 sel) { return ""; }
void m_resume(void *e) __asm__("__Unwind_Resume"); void m_resume(void *e) { abort(); }
void m_enter(eframe *f) __asm__("_aot_enter_c"); void m_enter(eframe *f) { abort(); }
void m_setjmp(void) __asm__("_aot_setjmp_c"); void m_setjmp(void) { abort(); }
void m_typed(eframe *f) __asm__("_aot_enter_typed_c"); void m_typed(eframe *f) { aot_enter_typed_c(f); }
void m_xcall(xframe *f) __asm__("_aot_xcall"); void aot_xcall(xframe *f) { m_xcall(f); }
void aot_call_generic(cpu_t *c, u64 target) { abort(); }

/* ---- native callees */
static tok_t got;
static u64 a0, a1, a2;
static int getprof(tok_t t, char *buf, u64 *size) { got = t; a0 = (u64)buf; a1 = (u64)size; return 7; }
static char *issue(const char *cls, const char *path, u32 flags, tok_t t) { got = t; a0 = (u64)cls; a1 = (u64)path; a2 = flags; return (char *)0x70c; }
static int awf(short ev, char *msg, int err, u32 auid, u32 euid, u32 egid, u32 ruid, u32 rgid, int pid, int sid, void *tid) {
    a0 = (u64)(ev + err + auid + euid + egid + ruid + rgid); a1 = ((u64)(u32)pid << 32) | (u32)sid; a2 = (u64)tid; return 9;
}

/* ---- a lifted method that takes a token by value, called from x86 (an NSXPC-style delegate): x2 points at a copy */
static u32 lifted_pid, lifted_ver;
static u64 lifted_after;
static void lifted_tok(cpu_t *c, u32 e) {
    const tok_t *t = (const tok_t *)c->x[2];
    lifted_pid = t->val[5], lifted_ver = t->val[7], lifted_after = c->x[3];
}
__attribute__((used)) static tentry t_tok = { lifted_tok, 0, "v56@0:8{?=[8I]}16q48", NULL };
void n_tok(u64, u64, tok_t, long);
__asm__(".intel_syntax noprefix\nn_tok: lea r11, [rip + t_tok]\n jmp _aot_enter_typed\n.att_syntax prefix\n");

static cpu_t *arm(void) {
    cpu_t *c = aot_cpu();
    memset(mem, 0, sizeof mem);
    c->sp = (u64)&armstack[2048];
    return c;
}
static void call(cpu_t *c, void *fn, const char *enc) {
    csig_cache cc = { enc, NULL };
    aot_call_csig(c, (u64)fn, &cc);
}

int main(int argc, char **argv) {
    if (argc != 4) return 2;
    tok_t t = {{501, 501, 20, 501, 20, 4242, 100004, 77}};
    char buf[64];
    u64 size = sizeof buf;
    /* secinitd: x0 -> the token copy, x1 -> the buffer, x2 -> its size */
    cpu_t *c = arm();
    c->x[0] = (u64)&t, c->x[1] = (u64)buf, c->x[2] = (u64)&size;
    memset(&got, 0, sizeof got);
    call(c, getprof, argv[1]);
    check("sandbox_proc_getprofilename: pid and pid version by value, buffer and size after it",
          got.val[5] == 4242 && got.val[7] == 77 && a0 == (u64)buf && a1 == (u64)&size && c->x[0] == 7);
    /* the token behind three scalars: x3 */
    c = arm();
    c->x[0] = 0xc1, c->x[1] = 0xa7, c->x[2] = 0x30020, c->x[3] = (u64)&t;
    memset(&got, 0, sizeof got);
    call(c, issue, argv[2]);
    check("sandbox_extension_issue_file_to_process: the token after class, path and flags",
          got.val[5] == 4242 && got.val[7] == 77 && a0 == 0xc1 && a1 == 0xa7 && a2 == 0x30020 && c->x[0] == 0x70c);
    /* audit_write_failure: eight in registers, then pid and session id in one arm64 stack word, the tid pointer next */
    c = arm();
    for (int i = 0; i < 8; i++) c->x[i] = i == 1 ? 0 : 1;
    u32 *s = (u32 *)c->sp;
    s[0] = 4242, s[1] = 100004;
    ((u64 *)c->sp)[1] = 0x71d;
    call(c, awf, argv[3]);
    check("audit_write_failure: pid and session id share a stack word, the pointer after them",
          a0 == 7 && a1 == ((4242ull << 32) | 100004) && a2 == 0x71d && c->x[0] == 9);
    /* x86 -> arm: the copy on the x86 stack becomes an address in x2, the argument after it x3 */
    aot_cpu()->sp = (u64)&armstack[2048];
    n_tok(0x5e1f, 0, t, 0x7e57);
    check("x86 caller: a lifted method gets the token's address, the next argument in place",
          lifted_pid == 4242 && lifted_ver == 77 && lifted_after == 0x7e57);
    return failed;
}
