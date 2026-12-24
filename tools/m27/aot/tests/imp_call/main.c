/* rt/aot_abi.c itself, compiled for Linux: arm code gets a native method's IMP and calls it through the pointer, as a
 * method swizzle does. The Objective-C runtime it looks up with dlsym is played by this program (see array_args). */
#include "aot_abi.c"
#include <stdarg.h>

typedef struct { double m[16]; } T;   /* CATransform3D */
typedef struct { double x, y, w, h; } R;
#define TENC "{CATransform3D=dddddddddddddddd}"
#define RENC "{CGRect={CGPoint=dd}{CGSize=dd}}"

static int failed;
static void check(const char *what, int ok) { printf("%s %s\n", ok ? "ok  " : "FAIL", what); failed |= !ok; }

/* ---- native methods */
static T got;
static u64 got_self, got_sel;
static void set_transform(u64 self, u64 sel, T t) { got = t; got_self = self; got_sel = sel; }
static R rect(u64 self, u64 sel, double k) { return (R){k, 2 * k, 3 * k, 4 * k}; }
static u64 is_on(u64 self, u64 sel) { return 0xabcdef00; } /* a BOOL: only al counts */
static u64 plain(u64 self, u64 sel, u64 a) { return a + 1; }
static void former(u64 self, u64 sel, T t) { got = t; got.m[0] += 100; }

/* variadic ones, which no table names; what arrived goes to text */
static char text[256];
static u64 inject(u64 self, u64 sel, const char *f, ...) { va_list a; va_start(a, f); vsnprintf(text, sizeof text, f, a); va_end(a); return 5; }
static u64 total(u64 self, u64 sel, u64 first, ...) {
    va_list a;
    va_start(a, first);
    u64 n = 0;
    for (u64 w = first; w; w = va_arg(a, u64)) n += w;
    va_end(a);
    return n;
}
static signed char wait_for(u64 self, u64 sel, double t, float u, int n, ...) {
    va_list a;
    va_start(a, n);
    u64 p = va_arg(a, u64), q = va_arg(a, u64);
    va_end(a);
    snprintf(text, sizeof text, "%g %g %d %llu %llu", t, u, n, (unsigned long long)p, (unsigned long long)q);
    return -1;
}
static u64 spill(u64 self, u64 sel, double t, const char *f, ...) {
    volatile double keep = t; /* saved among the prologue's moves */
    va_list a; va_start(a, f); vsnprintf(text, sizeof text, f, a); va_end(a);
    return keep * 100;
}
typedef struct { u64 w[5]; } P;
static void at(u64 self, u64 sel, P p, u64 level, const char *f, ...) {
    int n = snprintf(text, sizeof text, "%llu %llu %llu: ", (unsigned long long)p.w[0], (unsigned long long)p.w[4], (unsigned long long)level);
    va_list a; va_start(a, f); vsnprintf(text + n, sizeof text - n, f, a); va_end(a);
}
static u64 nine(u64 self, u64 sel, u64 a, u64 b, u64 c, u64 d, u64 e, u64 f, int g, ...) {
    va_list v; va_start(v, g); u64 h = va_arg(v, u64), i = va_arg(v, u64); va_end(v);
    return g * 100 + h * 10 + i;
}
static u64 same_name(u64 self, u64 sel, u64 a) { return a; }

/* ---- the Objective-C runtime: a method is one of these, a class any number, a selector its name */
typedef struct { const char *sel, *enc; void *imp; } method;
static method methods[] = {
    { "setTransform:", "v144@0:8" TENC "16", set_transform },
    { "rect:", RENC "24@0:8d16", rect },
    { "isOn", "B16@0:8", is_on },
    { "plain:", "Q24@0:8Q16", plain },
    { "methodForSelector:", "^?24@0:8:16", 0 },
    { "former:", "v144@0:8" TENC "16", former },
    { "inject:", "@24@0:8@16", inject },
    { "write:", "v24@0:8r*16", inject },
    { "total:", "Q24@0:8@16", total },
    { "wait:or:count:", "c32@0:8d16f24i28", wait_for },
    { "after:write:", "Q32@0:8d16r*24", spill },
    { "at:level:text:", "v72@0:8{?=QQQQQ}16Q56@64", at },
    { "a:b:c:d:e:f:g:", "Q68@0:8Q16Q24Q32Q40Q48Q56i64", nine },
    { "same:", "@24@0:8@16", same_name },
};
static int in_msgforward;
void m_forward(void) __asm__("_objc_msgForward"); void m_forward(void) { in_msgforward = 1; }
u64 object_getClass(u64 o) { return o; }
u64 class_getSuperclass(u64 c) { return c; }
method *class_getInstanceMethod(u64 c, const char *sel) {
    aot_cpu()->x[0] = 0xbad; /* +resolveInstanceMethod: was arm code */
    for (unsigned i = 0; i < sizeof methods / sizeof *methods; i++) if (!strcmp(methods[i].sel, sel)) return &methods[i];
    return NULL;
}
const char *method_getTypeEncoding(method *m) { return m->enc; }
void *method_getImplementation(method *m) { return m->imp; }
const char *method_getName(method *m) { return m->sel; }
const char *sel_getName(const char *sel) { return sel; }
static void *get_imp(u64 cls, const char *sel) { method *m = class_getInstanceMethod(cls, sel); return m && m->imp ? m->imp : m_forward; }
static void *set_imp(method *m, void *n) { void *o = m->imp; m->imp = n; return o; }
static void *replace(u64 cls, const char *sel, void *n, const char *t) { return set_imp(class_getInstanceMethod(cls, sel), n); }
static void *method_for(u64 self, u64 cmd, const char *sel) { return get_imp(self, sel); }
static u64 block[4], tramp;
u64 imp_getBlock(u64 imp) { return imp == tramp ? (u64)block : 0; }

/* a string object is a char * with an odd address */
u64 objc_getClass(const char *n) { return !strcmp(n, "NSString") ? 0x5712 : 0; }
u8 objc_opt_isKindOfClass(u64 o, u64 cls) { return cls == 0x5712 && o & 1; }
const char *CFStringGetCStringPtr(const void *s, u32 enc) { return s; }

/* ---- the rest of the runtime */
char __aot_img[1];
void *_NSConcreteGlobalBlock[32];
static u8 mem[CPU_PRE + sizeof(cpu_t)] __attribute__((aligned(64)));
static u64 armstack[4096] __attribute__((aligned(16)));
cpu_t *aot_cpu(void) { return (cpu_t *)(mem + CPU_PRE); }
void aot_err(const char *f, ...) { va_list a; va_start(a, f); vprintf(f, a); va_end(a); }
static int lifted_ok;
static void lifted_block(cpu_t *c, u32 e) { lifted_ok = c->x[0] == (u64)block && c->x[1] == 0x5e1f && ((T *)c->x[2])->m[0] == 1; }
int aot_find_fn(u64 pc, void (**fn)(cpu_t *, u32), u32 *entry) { if (pc != 0xa000) return 0; *fn = lifted_block; *entry = 0; return 1; }
int aot_is_entry(u64 t) { return 0; }
int aot_is_go(void) { return 0; }
void aot_go_leave(cpu_t *c) {}
void aot_call_vaint(cpu_t *c, u64 t, u32 n) { abort(); }
mach_port_t mach_task_self(void) { return 0; }
int mach_vm_read_overwrite(mach_port_t t, mach_vm_address_t a, mach_vm_size_t n, mach_vm_address_t d, mach_vm_size_t *g) { memcpy((void *)d, (void *)a, n); *g = n; return 0; }
void *_Block_copy(const void *b) { return (void *)b; }
/* referenced by aot_x86.s only */
void m_resume(void *e) __asm__("__Unwind_Resume"); void m_resume(void *e) { abort(); }
void m_enter(eframe *f) __asm__("_aot_enter_c"); void m_enter(eframe *f) { abort(); }
void m_setjmp(void) __asm__("_aot_setjmp_c"); void m_setjmp(void) { abort(); }
void m_typed(eframe *f) __asm__("_aot_enter_typed_c"); void m_typed(eframe *f) { abort(); }
void m_xcall(xframe *f) __asm__("_aot_xcall"); void aot_xcall(xframe *f) { m_xcall(f); }
void aot_call_generic(cpu_t *c, u64 target) {
    xframe f = { .target = target };
    memcpy(f.gpr, c->x, sizeof f.gpr);
    aot_xcall(&f);
    c->x[0] = f.orax;
}
/* the real one is in aot_rt.c; aot_ffi_call (aot_abi.c) calls it, and nothing here goes that way */
void aot_icall(cpu_t *c, u64 target) { if (!aot_call_imp(c, target)) aot_call_generic(c, target); }

static cpu_t *arm(u64 x0, const void *x1, const void *x2, const void *x3) {
    cpu_t *c = aot_cpu();
    memset(mem, 0, sizeof mem);
    c->sp = (u64)&armstack[2048];
    c->x[0] = x0, c->x[1] = (u64)x1, c->x[2] = (u64)x2, c->x[3] = (u64)x3;
    return c;
}
/* what aot_icall does with a target it knows nothing else about */
static int through_pointer(cpu_t *c, u64 imp) { int n = aot_call_imp(c, imp); if (!n) aot_call_generic(c, imp); return n; }
static const T id = {{1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, -.25, .25, 0, 1}};
/* a message with three register arguments and the variadic words on the arm stack */
static cpu_t *message(const char *sel, const void *x2, const void *x3, const void *x4, int n, ...) {
    cpu_t *c = arm(0x5e1f, sel, x2, x3);
    c->x[4] = (u64)x4;
    c->stack_lo = (u64)armstack, c->stack_hi = (u64)&armstack[4096];
    va_list a;
    va_start(a, n);
    for (int i = 0; i < n; i++) ((u64 *)c->sp)[i] = va_arg(a, u64);
    va_end(a);
    memset(text, 0, sizeof text);
    return c;
}
static u64 bits(double d) { u64 u; memcpy(&u, &d, 8); return u; }
static void send(cpu_t *c) { aot_msgsend(c, (u64)class_getInstanceMethod(0, (const char *)c->x[1])->imp, 0, 0); }
static int moved(const void *sel) { return !memcmp(&got, &id, sizeof got) && got_self == 0x5e1f && got_sel == (u64)sel; }

int main(void) {
    const char *st = "setTransform:";
    cpu_t *c = arm(7, st, 0, 0);
    aot_get_imp(c, (u64)get_imp, 0);
    u64 imp = c->x[0];
    check("class_getMethodImplementation gives the IMP itself", imp == (u64)set_transform);
    c = arm(0x5e1f, st, &id, 0);
    through_pointer(c, imp);
    check("a CATransform3D reaches the former implementation of a swizzled method", moved(st));

    c = arm(7, "rect:", 0, 0);
    aot_get_imp(c, (u64)get_imp, 0);
    imp = c->x[0];
    c = arm(0x5e1f, "rect:", 0, 0);
    c->v[0].df[0] = 3;
    through_pointer(c, imp);
    check("a CGRect comes back in d0..d3", c->v[0].df[0] == 3 && c->v[1].df[0] == 6 && c->v[2].df[0] == 9 && c->v[3].df[0] == 12);

    c = arm((u64)&methods[2], 0, 0, 0);
    aot_get_imp(c, (u64)method_getImplementation, 1);
    imp = c->x[0];
    c = arm(0x5e1f, "isOn", 0, 0);
    through_pointer(c, imp);
    check("method_getImplementation: a BOOL is extended", imp == (u64)is_on && c->x[0] == 0);

    c = arm(7, "plain:", 0, 0);
    aot_get_imp(c, (u64)get_imp, 0);
    imp = c->x[0];
    c = arm(0x5e1f, "plain:", (void *)41, 0);
    check("a method of plain arguments keeps the plain call", !through_pointer(c, imp) && c->x[0] == 42);

    c = arm((u64)&methods[5], (void *)set_transform, 0, 0);
    aot_get_imp(c, (u64)set_imp, 2);
    imp = c->x[0];
    c = arm(0x5e1f, "former:", &id, 0);
    through_pointer(c, imp);
    check("method_setImplementation: the former one is known", imp == (u64)former && got.m[0] == 101 && got.m[13] == .25);

    /* no entry yet for this one: known through methodForSelector: alone */
    methods[0].imp = former;
    imps[imp_slot((u64)former)] = NULL;
    c = arm(7, st, (void *)set_transform, "types");
    aot_get_imp(c, (u64)replace, 3);
    imp = c->x[0];
    c = arm(0x5e1f, st, &id, 0);
    check("class_replaceMethod: the former one is known", imp == (u64)former && through_pointer(c, imp) && got.m[0] == 101);

    imps[imp_slot((u64)set_transform)] = NULL;
    c = arm(0x5e1f, "methodForSelector:", st, 0);
    aot_msgsend(c, (u64)method_for, (u64)method_for, 0);
    imp = c->x[0];
    memset(&got, 0, sizeof got);
    c = arm(0x5e1f, st, &id, 0);
    check("methodForSelector: the IMP is known", imp == (u64)set_transform && through_pointer(c, imp) && moved(st));

    methods[0].imp = NULL;
    c = arm(7, st, 0, 0);
    aot_get_imp(c, (u64)get_imp, 0);
    imp = c->x[0];
    c = arm(0x5e1f, st, &id, 0);
    check("the forwarder has no type of its own", imp == (u64)m_forward && !through_pointer(c, imp) && in_msgforward);

    /* the former implementation was a block of this image, behind libobjc's x86 trampoline */
    methods[0].imp = former;
    tramp = (u64)former;
    block[2] = 0xa000;
    c = arm(7, st, 0, 0);
    aot_get_imp(c, (u64)get_imp, 0);
    c = arm(0x5e1f, st, &id, 0);
    through_pointer(c, tramp);
    check("a block of this image is called straight", lifted_ok);

    /* variadic methods are known by their code */
    static const char objf[] __attribute__((aligned(16))) = "?%s has %d of %.2f, %s", objl[] __attribute__((aligned(16))) = "?100%d", cf[] __attribute__((aligned(16))) = "%.1f %d";
    c = message("inject:", objf + 1, 0, 0, 4, "text", 7ull, bits(2.5), "end");
    send(c);
    check("a variadic method with a string format", !strcmp(text, "text has 7 of 2.50, end") && c->x[0] == 5);
    c = message("write:", cf, 0, 0, 2, bits(1.5), 3ull);
    send(c);
    check("a variadic method with a C format", !strcmp(text, "1.5 3"));
    c = message("total:", (void *)16, 0, 0, 10, 1ull, 2ull, 3ull, 4ull, 5ull, 6ull, 7ull, 8ull, 9ull, 0ull);
    send(c);
    check("a list that ends with nil", c->x[0] == 61);
    c = message("total:", objl + 1, 0, 0, 5, 1ull, 2ull, 3ull, 4ull, 0ull);
    send(c);
    check("a list whose first object is a string with a % in it", c->x[0] == (u64)(objl + 1) + 10);
    c = message("total:", (void *)1000, 0, 0, 0);
    for (int i = 0; i < 40; i++) ((u64 *)c->sp)[i] = 1;
    ((u64 *)c->sp)[40] = 0;
    send(c);
    check("a list longer than the registers and 16 words", c->x[0] == 1040);
    c = message("wait:or:count:", (void *)2, 0, 0, 2, 11ull, 12ull);
    c->v[0].df[0] = .5;
    ((float *)&c->v[1])[0] = .25f;
    send(c);
    check("double, float and int before the variadic part, a BOOL result", !strcmp(text, "0.5 0.25 2 11 12") && (u32)c->x[0] == 0xffffffff);
    c = message("after:write:", cf, 0, 0, 2, bits(8.5), 6ull);
    c->v[0].df[0] = .25;
    send(c);
    check("a double before a C format", !strcmp(text, "8.5 6") && c->x[0] == 25);
    static const P place = {{ 1, 2, 3, 4, 5 }};
    c = message("at:level:text:", &place, (void *)9, objf + 1, 4, "x", 1ull, bits(4), "y");
    send(c);
    check("a struct by value before the format", !strcmp(text, "1 5 9: x has 1 of 4.00, y"));
    c = message("a:b:c:d:e:f:g:", 0, 0, 0, 3, 3ull, 4ull, 5ull);
    send(c);
    check("the variadic part begins after the fixed arguments on the arm stack", c->x[0] == 345);
    c = message("same:", objf + 1, 0, 0, 0);
    send(c);
    check("a plain method with a string argument is no variadic one", c->x[0] == (u64)(objf + 1) && get_plan(0, 0x5e1f, (u64)"same:")->kind == P_GENERIC);
    return failed;
}
