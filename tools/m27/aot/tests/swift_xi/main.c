/* rt/aot_abi.c itself, compiled for Linux: the arm-rule copies of libswiftCore's builtin value witnesses and the bridge that
 * converts nested Optionals around a native Swift call. The native tables and the callee are played by this program. */
#include "aot_abi.c"
#include <stdarg.h>
#include "probe.h"

static const char *enc;
static int failed;
static void check(const char *what, int ok) { printf("%s %s\n", ok ? "ok  " : "FAIL", what); failed |= !ok; }
/* ---- the Objective-C runtime (not used here) */
u64 object_getClass(u64 o) { return o; }
u64 class_getSuperclass(u64 c) { return c; }
void *class_getInstanceMethod(u64 c, u64 sel) { return (void *)sel; }
const char *method_getTypeEncoding(void *m) { return enc; }
const char *sel_getName(u64 sel) { return (const char *)sel; }
/* ---- the rest of the runtime */
char __aot_img[1];
void *_NSConcreteGlobalBlock[32];
static u8 mem[CPU_PRE + sizeof(cpu_t)] __attribute__((aligned(64)));
cpu_t *aot_cpu(void) { return (cpu_t *)(mem + CPU_PRE); }
void aot_err(const char *f, ...) { va_list a; va_start(a, f); vprintf(f, a); va_end(a); }
int aot_find_fn(u64 pc, void (**fn)(cpu_t *, u32), u32 *entry) { return 0; }
int aot_is_go(void) { return 0; }
void aot_go_leave(cpu_t *c) {}
void aot_fenv(cpu_t *c, u32 which) { abort(); }
void aot_pthread_stack(cpu_t *c, u64 t, u32 how) { abort(); }
void aot_longjmp(cpu_t *c, u32 how) { abort(); }
void aot_call_vaint(cpu_t *c, u64 t, u32 n) { abort(); }
mach_port_t mach_task_self(void) { return 0; }
int mach_vm_read_overwrite(mach_port_t t, mach_vm_address_t a, mach_vm_size_t n, mach_vm_address_t d, mach_vm_size_t *g) { memcpy((void *)d, (void *)a, n); *g = n; return 0; }
void *_Block_copy(const void *b) { return (void *)b; }
/* referenced by aot_x86.s only */
void m_resume(void *e) __asm__("__Unwind_Resume"); void m_resume(void *e) { abort(); }
void m_enter(eframe *f) __asm__("_aot_enter_c"); void m_enter(eframe *f) { abort(); }
void m_setjmp(void) __asm__("_aot_setjmp_c"); void m_setjmp(void) { abort(); }
/* Mach-O names for the two calls between the asm and C */
void m_typed(eframe *f) __asm__("_aot_enter_typed_c"); void m_typed(eframe *f) { aot_enter_typed_c(f); }
void m_xcall(xframe *f) __asm__("_aot_xcall"); void aot_xcall(xframe *f) { m_xcall(f); }

/* ---- the native side: libswiftCore's tables with the x86 rule, a callee */
static int copies;
static void *n_ib(void *d, void *s, const void *m) { copies++; memcpy(d, s, 8); return d; }
static void n_de(void *o, const void *m) { copies++; }
static void *n_cp(void *d, void *s, const void *m) { copies++; memcpy(d, s, 8); return d; }
static unsigned n_get(const void *v, unsigned e, const void *m) { u64 x; memcpy(&x, v, 8); return x < (1ull << 32) && !(x & 1) ? (unsigned)(x >> 1) + 1 : 0; }
static void n_store(void *v, unsigned t, unsigned e, const void *m) { if (t) { u64 x = (u64)(t - 1) << 1; memcpy(v, &x, 8); } }
#define NATIVE(sym) swift_vwt sym = { n_ib, n_de, n_cp, n_cp, n_cp, n_cp, n_get, n_store, 8, 8, 0x10007, 0x7fffffff };
NATIVE(nat_Bo) NATIVE(nat_BO) NATIVE(nat_Bb)
extern swift_vwt e_Bo __asm__("$sBoWV") __attribute__((alias("nat_Bo")));
extern swift_vwt e_BO __asm__("$sBOWV") __attribute__((alias("nat_BO")));
extern swift_vwt e_Bb __asm__("$sBbWV") __attribute__((alias("nat_Bb")));

static int entry;
int aot_is_entry(u64 t) { return entry; }
static u64 seen[8];
/* the native callee: what it was handed, and K?? nil (#1, x86 rule) and String?? nil back */
void aot_call_generic(cpu_t *c, u64 target) {
    memcpy(seen, c->x, sizeof seen);
    c->x[0] = 2;
    c->x[1] = 2;
    c->x[2] = 4;
    c->x[3] = 0x7f0012345670;
}

int main(int argc, char **argv) {
    if (argc > 1) { /* for the comparison with arm64.expected */
        PROBE("Bo", &aot_xi_Bo, 0); PROBE("BO", &aot_xi_BO, 0); PROBE("Bb", &aot_xi_Bb, 0);
        return 0;
    }
    /* the bridge: arguments x0 (K??), x2 (String?? word 1), x5 ([T]???) are converted; x1 is an Int that stays */
    cpu_t *c = aot_cpu();
    memset(mem, 0, sizeof mem);
    u64 in[8] = { 1, 1, 1, 0x7f0012345670, 0, 2, 0, 0 };
    memcpy(c->x, in, sizeof in);
    aot_call_swiftxi(c, 0x1234, 0b100101 | 0b1101 << 8);
    check("K?? nil goes to x86 as 2", seen[0] == 2);
    check("an Int argument stays", seen[1] == 1);
    check("String?? nil word goes as 2", seen[2] == 2);
    check("[T]??? nil goes as 4", seen[5] == 4);
    check("K?? nil comes back as 1", c->x[0] == 1);
    check("an Int result stays", c->x[1] == 2);
    check("#2 comes back as 2", c->x[2] == 2);
    check("an object stays", c->x[3] == 0x7f0012345670);
    entry = 1;
    memcpy(c->x, in, sizeof in);
    aot_call_swiftxi(c, 0x1234, 0xffff);
    check("a translated callee gets the arm values", seen[0] == 1 && seen[2] == 1 && seen[5] == 2);
    check("and its results stay", c->x[0] == 2 && c->x[2] == 4);
    entry = 0;
    check("odd x86 values (tagged pointers) stay", xi_to_arm(0x7f0012345671) == 0x7f0012345671 && xi_to_arm(3) == 3);
    check("objects stay going out", xi_to_x86(0x7f0012345670) == 0x7f0012345670 && xi_to_x86(0) == 0);

    /* the tables: arm rule for the empty cases, native witnesses for the rest */
    const swift_vwt *t[3] = { &aot_xi_Bo, &aot_xi_BO, &aot_xi_Bb };
    for (int k = 0; k < 3; k++) {
        u64 v = 0x7f0012345670, w = 0;
        check("a value is a payload", t[k]->get_tag(&v, 2, 0) == 0);
        t[k]->store_tag(&v, 2, 2, 0);
        check("empty case 2 (#1) stores 1", v == 1);
        check("1 reads as case 2", t[k]->get_tag(&v, 2, 0) == 2);
        t[k]->store_tag(&v, 1, 2, 0);
        check("case 1 (#0) stores 0", v == 0 && t[k]->get_tag(&v, 2, 0) == 1);
        v = 0x7f0012345670;
        t[k]->store_tag(&v, 0, 2, 0);
        check("case 0 leaves the payload", v == 0x7f0012345670);
        copies = 0;
        t[k]->init_copy(&w, &v, 0);
        t[k]->assign_copy(&w, &v, 0);
        t[k]->init_take(&w, &v, 0);
        t[k]->assign_take(&w, &v, 0);
        t[k]->destroy(&w, 0);
        t[k]->init_buffer(&w, &v, 0);
        check("copies and destroys go to the native table", copies == 6 && w == v);
        check("size, stride, flags and count are libswiftCore's", t[k]->size == 8 && t[k]->stride == 8 && t[k]->flags == 0x10007 && t[k]->xi_count == 0x7fffffff);
        /* more empty cases than extra inhabitants: a tag byte after the payload */
        u8 b[9] = { 0 };
        t[k]->store_tag(b, 0x7fffffffu + 3, 0x7fffffffu + 5, 0);
        check("past the count: index in the payload, tag byte 1", b[0] == 2 && b[8] == 1);
        check("and read back", t[k]->get_tag(b, 0x7fffffffu + 5, 0) == 0x7fffffffu + 3);
        t[k]->store_tag(b, 4, 0x7fffffffu + 5, 0);
        check("below the count: tag byte 0", b[8] == 0 && b[0] == 3 && t[k]->get_tag(b, 0x7fffffffu + 5, 0) == 4);
    }
    /* what the x86 rule would make of an arm value, which the copies exist for */
    u64 one = 1;
    check("the native table takes arm's 1 for an object", nat_Bo.get_tag(&one, 2, 0) == 0);
    printf("%s\n", failed ? "FAILED" : "all ok");
    return failed;
}
