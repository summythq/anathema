/* rt/aot_abi.c itself, compiled for Linux: arm code calls the value witnesses of `(any P)??` and `C??`. The witnesses of
 * libswiftCore's Optional are played by this program and know x86_64's rule only: 0 and 2 are the two nils. */
#include "aot_abi.c"
#include <stdarg.h>

char __aot_img[1];
void *_NSConcreteGlobalBlock[32];
static int failed;
static void check(const char *what, int ok) { printf("%s %s\n", ok ? "ok  " : "FAIL", what); failed |= !ok; }

static u8 mem[CPU_PRE + sizeof(cpu_t)] __attribute__((aligned(64)));
cpu_t *aot_cpu(void) { return (cpu_t *)(mem + CPU_PRE); }
void aot_err(const char *f, ...) { va_list a; va_start(a, f); vprintf(f, a); va_end(a); }
int aot_is_entry(u64 t) { return 0; }
void aot_call_generic(cpu_t *c, u64 t) { c->x[0] = ((u64 (*)(u64, u64, u64, u64))t)(c->x[0], c->x[1], c->x[2], c->x[3]); }

/* referenced by aot_x86.s only */
void m_resume(void *e) __asm__("__Unwind_Resume"); void m_resume(void *e) { abort(); }
void m_enter(eframe *f) __asm__("_aot_enter_c"); void m_enter(eframe *f) { abort(); }
void m_setjmp(void) __asm__("_aot_setjmp_c"); void m_setjmp(void) { abort(); }
void m_typed(eframe *f) __asm__("_aot_enter_typed_c"); void m_typed(eframe *f) { abort(); }

/* ---- the native side */
static u64 destroyed, retained; /* the type word of the value the witness took for one */
static int word_of(const u64 *md) { while (md[0] == 0x202) md = (const u64 *)md[2]; return md[0] == 0x303 && (u32)md[1] >> 24 == 0x80 ? 3 : 0; }
static u64 size_of(const u64 *md) { return ((const u64 *)md[-1])[8]; }
static int empty(u64 w) { return w == 0 || w == 2; }
static u64 n_destroy(u64 *v, const u64 *md) { u64 w = v[word_of(md)]; if (!empty(w)) destroyed = w; return 77; }
static u64 *n_init(u64 *d, u64 *s, const u64 *md) { u64 w = s[word_of(md)]; if (!empty(w)) retained = w; memcpy(d, s, size_of(md)); return d; }
static u64 *n_assign(u64 *d, u64 *s, const u64 *md) { n_destroy(d, md); return n_init(d, s, md); }
static u64 n_single(u64 *v, u32 n, const u64 *md) { u64 w = v[word_of(md)], d = md[0] == 0x202; return w < 64 && !(w & 1) && w / 2 >= d ? w / 2 - d + 1 : 0; }
static u64 n_tag(u64 *v, const u64 *md) { return n_single(v, 1, (const u64 *)md[2]); }

static u64 vwt[12] = { 0, (u64)n_destroy, (u64)n_init, (u64)n_assign, (u64)n_init, (u64)n_assign, (u64)n_single, 0, 40, 40, 0, (u64)n_tag };
static u64 vwt8[12] = { 0, (u64)n_destroy, (u64)n_init, (u64)n_assign, (u64)n_init, (u64)n_assign, (u64)n_single, 0, 8, 8, 0, (u64)n_tag };
#define TYPE(name, table, ...) static u64 name##_[] = { (u64)table, __VA_ARGS__ }; static u64 *const name = name##_ + 1
TYPE(any_p, 0, 0x303, 1ull << 32 | 0x80000001); /* one protocol, any type */
TYPE(any_c, 0, 0x303, 1ull << 32 | 0x00000001); /* a class-bound one */
TYPE(error, 0, 0x303, 1ull << 32 | 0x81000001);
TYPE(class, 0, 0x7f0000001000);
TYPE(objc_class, 0, 0x305);
TYPE(string, 0, 0x200);
TYPE(p1, vwt, 0x202, 0, (u64)(any_p_ + 1)); TYPE(p2, vwt, 0x202, 0, (u64)(p1_ + 1));
TYPE(c1, vwt8, 0x202, 0, 0); TYPE(c2, vwt8, 0x202, 0, (u64)(c1_ + 1));
TYPE(s1, vwt, 0x202, 0, (u64)(string_ + 1)); TYPE(s2, vwt, 0x202, 0, (u64)(s1_ + 1));

static u64 call(int op, u64 a, u64 b, u64 d) {
    static csig_cache cc[8];
    static char enc[8][4];
    static const u8 slot[8] = { 0, 1, 2, 3, 4, 5, 6, 11 };
    snprintf(enc[op], 4, "!o%d", op);
    cc[op].enc = enc[op], cc[op].sig = 0;
    cpu_t *c = aot_cpu();
    c->x[0] = a, c->x[1] = b, c->x[2] = d;
    destroyed = retained = 0;
    aot_call_csig(c, vwt[slot[op]], &cc[op]);
    return c->x[0];
}
#define P(v) (u64)(v)
#define D(...) ((u64[5]){ __VA_ARGS__ })
/* what the runtime asks for a type that has the witnesses */
const u64 *swift_getTypeByMangledNameInContext(const char *n, size_t len, const void *ctx, const void *args) { return len == 6 && !memcmp(n, "ypSgSg", 6) ? p2 : NULL; }
int main(void) {
    check("the witnesses are found by address", aot_optional_op(P(n_destroy)) == 1 && aot_optional_op(P(n_assign)) == 3 && aot_optional_op(P(n_single)) == 6 && aot_optional_op(P(n_tag)) == 7);
    check("others aren't", !aot_optional_op(P(word_of)));
    const u64 T = 0x7ff840001000, R = 0x600000001230;
    u64 *none = D(0, 0, 0, 1), *some_nil = D(0, 0, 0, 0), *native = D(0, 0, 0, 2), *some = D(9, 8, 7, T, 6);
    u64 d[5];
#define SET(v) memcpy(d, v, 40)
    call(1, P(none), P(p2), 0); check("destroying the nil of an unread lazy var does nothing", !destroyed);
    call(1, P(some), P(p2), 0); check("a value is destroyed", destroyed == T);
    SET(some); check("copy of nil", call(2, P(d), P(none), P(p2)) == P(d) && d[3] == 1 && !retained);
    SET(none); call(2, P(d), P(native), P(p2)); check("a nil that native code made stays as it is", d[3] == 2);
    SET(none); call(2, P(d), P(some), P(p2)); check("copy of a value", retained == T && !memcmp(d, some, 40));
    SET(none); call(3, P(d), P(some), P(p2)); check("a value over nil", retained == T && !destroyed && !memcmp(d, some, 40));
    SET(some); check("nil over a value", call(3, P(d), P(none), P(p2)) == P(d) && destroyed == T && !retained && d[3] == 1);
    SET(none); call(5, P(d), P(none), P(p2)); check("nil over nil", !destroyed && !retained && d[3] == 1);
    SET(none); call(3, P(d), P(d), P(p2)); check("nil over itself", !destroyed && !retained && d[3] == 1);
    SET(some); call(4, P(d), P(none), P(p2)); check("move of nil", d[3] == 1 && !retained);
    check("getEnumTag", call(7, P(none), P(p2), 0) == 1 && call(7, P(some_nil), P(p2), 0) == 0 && call(7, P(native), P(p2), 0) == 1 && call(7, P(some), P(p2), 0) == 0);
    check("the value isn't changed by reading it", none[3] == 1);
    check("the outer nil of an inner type", call(6, P(none), 1, P(p1)) == 1 && call(6, P(some_nil), 1, P(p1)) == 0 && call(6, P(some), 1, P(p1)) == 0);
    u64 *const refs[] = { any_c, error, class, objc_class };
    for (int i = 0; i < 4; i++) {
        c1[2] = P(refs[i]);
        call(1, P(D(1)), P(c2), 0); check("nil of a reference", !destroyed);
        call(1, P(D(R)), P(c2), 0); check("a reference", destroyed == R);
        d[0] = R, d[1] = 5; call(3, P(d), P(D(1)), P(c2)); check("nil over a reference, its word only", destroyed == R && d[0] == 1 && d[1] == 5);
    }
    call(1, P(none), P(p1), 0); check("1 is no case of a plain Optional", destroyed == 1);
    call(1, P(D(1)), P(s2), 0); check("other payloads go to the witness as they are", destroyed == 1);
    printf("%s\n", failed ? "FAILED" : "all ok");
    return failed;
}
