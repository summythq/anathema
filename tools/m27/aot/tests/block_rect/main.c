/* A block that takes an NSRect by value (an NSImage drawing handler, BOOL (^)(NSRect)), through the real rt/aot_abi.c
 * and rt/aot_x86.s: x86_64 passes the rect in memory, arm64 in d0..d3. m27aot gives such an invoke a typed entry
 * (objc::block_types); this checks that entry from a native caller, and the call another translated image makes to it
 * (aot_typed_stub_call), which must not use the word mapping between translated images. */
#include "aot_abi.c"
#include <stdarg.h>

typedef struct { double x, y, w, h; } R;
typedef struct { void *isa; int flags, res; void *invoke; void *desc; } blk;

static int failed;
static void check(const char *what, int ok) { printf("%s %s\n", ok ? "ok  " : "FAIL", what); failed |= !ok; }

/* ---- the runtime around aot_abi.c */
u64 object_getClass(u64 o) { return o; }
u64 class_getSuperclass(u64 c) { return c; }
void *class_getInstanceMethod(u64 c, u64 sel) { return NULL; }
const char *method_getTypeEncoding(void *m) { return NULL; }
const char *sel_getName(u64 sel) { return (const char *)sel; }
char __aot_img[1];
void *_NSConcreteGlobalBlock[32];
static u8 mem[CPU_PRE + sizeof(cpu_t)] __attribute__((aligned(64)));
static u64 armstack[8192] __attribute__((aligned(16)));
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
void m_resume(void *e) __asm__("__Unwind_Resume"); void m_resume(void *e) { abort(); }
void m_enter(eframe *f) __asm__("_aot_enter_c"); void m_enter(eframe *f) { abort(); }
void m_setjmp(void) __asm__("_aot_setjmp_c"); void m_setjmp(void) { abort(); }
void m_typed(eframe *f) __asm__("_aot_enter_typed_c"); void m_typed(eframe *f) { aot_enter_typed_c(f); }
void m_xcall(xframe *f) __asm__("_aot_xcall"); void aot_xcall(xframe *f) { m_xcall(f); }
void aot_call_generic(cpu_t *c, u64 target) { abort(); }

/* ---- the lifted invoke: arm64 gets the block in x0 and the rect in d0..d3 */
static R got;
static u64 got_blk;
static void lifted_draw(cpu_t *c, u32 e) {
    got = (R){c->v[0].df[0], c->v[1].df[0], c->v[2].df[0], c->v[3].df[0]};
    got_blk = c->x[0];
    c->x[0] = got.w == 30 && got.h == 40;
}
__attribute__((used)) static tentry t_draw = {lifted_draw, 0, "B40@?0{CGRect={CGPoint=dd}{CGSize=dd}}8", NULL};
int n_draw(void *, R);
__asm__(".intel_syntax noprefix\nn_draw: lea r11, [rip + t_draw]\n jmp _aot_enter_typed\n.att_syntax prefix\n");

int main(void) {
    cpu_t *c = aot_cpu();
    blk b = {_NSConcreteGlobalBlock, 0x50000000, 0, (void *)n_draw, NULL};

    /* AppKit calls the drawing handler: the NSRect is on the x86 stack */
    c->sp = (u64)&armstack[4096];
    int r = n_draw(&b, (R){10, 20, 30, 40});
    check("x86 caller: the typed block entry gets the rect in d0..d3", r == 1 && got.x == 10 && got.y == 20 && got.w == 30 && got.h == 40 && got_blk == (u64)&b);

    /* another translated image calls the invoke from arm code: x0 = block, d0..d3 = rect */
    memset(&got, 0, sizeof got);
    memset(c->x, 0, sizeof c->x);
    c->sp = (u64)&armstack[4096];
    c->x[0] = (u64)&b;
    c->v[0].df[0] = 1, c->v[1].df[0] = 2, c->v[2].df[0] = 3, c->v[3].df[0] = 4;
    check("arm caller: the stub is recognised as another image's typed entry", aot_typed_stub_call(c, (u64)n_draw));
    check("arm caller: the rect arrives through the typed entry", got.x == 1 && got.y == 2 && got.w == 3 && got.h == 4 && got_blk == (u64)&b);
    check("arm caller: the BOOL comes back", c->x[0] == 0);

    /* a plain function is left to the generic bridge */
    check("a function that is no typed entry is not taken", !aot_typed_stub_call(c, (u64)check));
    return failed;
}
