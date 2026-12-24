/* rt/aot_abi.c itself, compiled for Linux, between a made-up arm caller and native x86_64 functions that take and return
 * structs of floating-point members and vectors; argv has the encodings the tables give for them (bridge::aggregate_tests).
 * arm64 has up to four members of one kind in v registers, each its own; x86_64 copies what is over 16 bytes on the stack,
 * returns it through a hidden pointer and packs two floats into one register. */
#include "aot_abi.c"
#include <stdarg.h>

typedef struct { double v[4]; } R;
typedef struct { double v[3]; } D3;
typedef struct { float a, b; } F2;
typedef struct { float a, b, c; } F3;
typedef struct { long v[11]; } Buf;
typedef struct { long v[4]; } I4;
typedef float V4 __attribute__((vector_size(16)));
typedef struct { V4 c[4]; } M4;
typedef struct { V4 c[3]; } M3;
typedef struct { float a, b, c; short s; struct { u16 u : 3, m : 1, n : 1, r : 11; } f; } Len; /* TemplateUI's length */
typedef struct { float a, b, c, d; u32 u : 3; } Big;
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
static R add(R i, R j, u64 e) { for (int k = 0; k < 4; k++) i.v[k] += e >> k & 1 ? j.v[k] : 0; return i; }
static long str(R i) { return i.v[0] * 1000 + i.v[1] * 100 + i.v[2] * 10 + i.v[3]; }
static R map(R a, R b, R c) { for (int k = 0; k < 4; k++) a.v[k] += c.v[k] - b.v[k]; return a; }
static R ints(I4 r) { return (R){{r.v[0], r.v[1], r.v[2], r.v[3]}}; }
static D3 make3(double a, double b, double c) { return (D3){{a, b, c}}; }
static F2 pt2(Buf b, u64 i) { return (F2){b.v[i], b.v[10]}; }
static F3 pt3(Buf b, u64 i) { return (F3){b.v[i], b.v[i + 1], b.v[10]}; }
static M4 mat4(M4 m) { for (int i = 0; i < 4; i++) m.c[i] = m.c[i] * (float)(i + 2) + (V4){1, 2, 3, 4}; return m; }
static M3 mat3(M3 m) { for (int i = 0; i < 3; i++) m.c[i] = m.c[i] * (float)(i + 2) + (V4){1, 2, 3, 4}; return m; }
static Len len(Len l, u16 k) { l.a += k; l.s = (short)-l.s; l.f.u = 5; l.f.r += k; return l; }
static Big big(u16 k) { return (Big){k, 2, 3, 4, 5}; }
static M4 swapped(M4 m) { M4 r = {{m.c[3], m.c[2], m.c[1], m.c[0]}}; return r; }

/* ---- a lifted function that takes and returns a matrix, entered from x86_64 */
static void lifted(cpu_t *c, u32 e) { v128 t = c->v[0]; c->v[0] = c->v[3]; c->v[3] = t; t = c->v[1]; c->v[1] = c->v[2]; c->v[2] = t; }
__attribute__((used)) static tentry t_mat = { lifted, 0, "{?=ZZZZ}{?=ZZZZ}", NULL };
M4 n_mat(M4);
__asm__(".intel_syntax noprefix\nn_mat: lea r11, [rip + t_mat]\n jmp _aot_enter_typed\n.att_syntax prefix\n");

static cpu_t *arm(void) {
    cpu_t *c = aot_cpu();
    memset(mem, 0, sizeof mem);
    c->sp = (u64)&armstack[2048];
    for (int i = 0; i < 8; i++) c->v[i].d[1] = 0x7777777777777777; /* the upper half is junk for a double */
    return c;
}
static void setd(cpu_t *c, int r, double d) { memcpy(&c->v[r], &d, 8); }
static double getd(cpu_t *c, int r) { double d; memcpy(&d, &c->v[r], 8); return d; }
static float getf(cpu_t *c, int r) { float f; memcpy(&f, &c->v[r], 4); return f; }
static void call(cpu_t *c, void *fn, const char *enc) {
    csig_cache cc = { enc, NULL };
    aot_call_csig(c, (u64)fn, &cc);
}

int main(int argc, char **argv) {
    if (argc != 10) return 2;
    cpu_t *c = arm();
    for (int i = 0; i < 8; i++) setd(c, i, i < 4 ? i + 1 : 10 * (i - 3));
    c->x[0] = 13;
    call(c, add, argv[1]);
    check("two insets and a mask, insets back", getd(c, 0) == 11 && getd(c, 1) == 2 && getd(c, 2) == 33 && getd(c, 3) == 44);
    c = arm();
    for (int i = 0; i < 4; i++) setd(c, i, i + 1);
    call(c, str, argv[2]);
    check("insets, a pointer back", c->x[0] == 1234);
    c = arm();
    for (int i = 0; i < 8; i++) setd(c, i, i < 4 ? 100 * (i + 1) : 10 * (i - 3));
    for (int i = 0; i < 4; i++) ((double *)c->sp)[i] = i + 1;
    call(c, map, argv[3]);
    check("the third rect from the arm stack", getd(c, 0) == 91 && getd(c, 1) == 182 && getd(c, 2) == 273 && getd(c, 3) == 364);
    I4 n = {{5, 6, 7, 8}};
    c = arm();
    c->x[0] = (u64)&n;
    call(c, ints, argv[4]);
    check("four integers by reference, a rect back", getd(c, 0) == 5 && getd(c, 1) == 6 && getd(c, 2) == 7 && getd(c, 3) == 8);
    c = arm();
    for (int i = 0; i < 3; i++) setd(c, i, i + 1);
    call(c, make3, argv[5]);
    check("three doubles back", getd(c, 0) == 1 && getd(c, 1) == 2 && getd(c, 2) == 3);
    Buf b;
    for (int i = 0; i < 11; i++) b.v[i] = i;
    c = arm();
    c->x[0] = (u64)&b, c->x[1] = 3;
    call(c, pt2, argv[6]);
    check("two floats back, one register each", getf(c, 0) == 3 && getf(c, 1) == 10);
    c = arm();
    c->x[0] = (u64)&b, c->x[1] = 4;
    call(c, pt3, argv[7]);
    check("three floats back", getf(c, 0) == 4 && getf(c, 1) == 5 && getf(c, 2) == 10);
    for (int cols = 4; cols >= 3; cols--) {
        M4 m;
        for (int i = 0; i < 16; i++) ((float *)&m)[i] = i + 1;
        c = arm();
        memcpy(c->v, &m, 16 * cols);
        if (cols == 4) { call(c, mat4, argv[8]); m = mat4(m); }
        else { M3 t; call(c, mat3, argv[9]); memcpy(&t, &m, sizeof t); t = mat3(t); memcpy(&m, &t, sizeof t); }
        check(cols == 4 ? "a 4x4 matrix" : "a 3x3 matrix", !memcmp(c->v, &m, 16 * cols));
    }
    Len l = {1.5f, 2, 3, 77, {1, 1, 0, 1000}}, want_l = len(l, 9);
    u64 canary[4] = {1, 2, 3, 4};
    c = arm();
    memcpy(c->x, &l, sizeof l);
    c->x[2] = 9, c->x[8] = (u64)canary;
    call(c, len, "{?=fffs{?=b3b1b1b11}}{?=fffs{?=b3b1b1b11}}S");
    check("floats, a short and bitfields in 16 bytes: x0 and x1", !memcmp(c->x, &want_l, sizeof l));
    check("nothing written where x8 points", canary[0] == 1 && canary[1] == 2 && canary[2] == 3 && canary[3] == 4);
    c = arm();
    Big g = {0};
    c->x[0] = 6, c->x[8] = (u64)&g;
    call(c, big, "{?=ffff\"u\"b3}S");
    check("20 bytes with a bitfield come back through x8", g.a == 6 && g.d == 4 && g.u == 5);
    M4 m;
    for (int i = 0; i < 16; i++) ((float *)&m)[i] = i + 1;
    arm();
    M4 got = n_mat(m), want = swapped(m);
    check("a matrix into lifted code and back", !memcmp(&got, &want, sizeof got));
    return failed;
}
