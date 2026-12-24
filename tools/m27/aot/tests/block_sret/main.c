/* A typed entry that returns a struct in memory, called from another translated image, through the real rt/aot_rt.c,
 * rt/aot_abi.c and rt/aot_x86.s. The arm caller has set x8 to its buffer, so the call is an aot_icall_sret (lift.rs,
 * sret_indirect). The typed entry takes SysV: the buffer in rdi, then the block, a rect in memory. With the word mapping
 * the block arrived as the buffer, and the result was written over it. */
#include "aot_rt.c"
#undef sigset_t

typedef struct { double x, y, w, h; } R;
typedef struct { double m[6]; } A; /* CGAffineTransform */
typedef struct { void *isa; int flags, res; void *invoke; void *desc; } blk;

int pthread_main_np(void) { return 0; }
pthread_introspection_hook_t pthread_introspection_hook_install(pthread_introspection_hook_t h) { return 0; }
void aot_eh_init(void) {}
int sysctlbyname(const char *n, void *o, size_t *ol, void *nw, size_t nl) { return -1; }
char __aot_img[1];
const char aot_name[] = "block_sret";
const aot_fent aot_ftab[1];
const u64 aot_nftab, aot_code_lo, aot_code_hi, aot_tlv_sect[2];
const char *const aot_icsig_names[1];
csig_cache aot_icsig_cc[1];
const unsigned aot_nicsig;
int aot_regarg_call(cpu_t *c, u64 target) { return 0; }
/* the names aot_x86.s has on Darwin */
void aot_enter_typed_c(eframe *);
void m_typed(eframe *f) __asm__("_aot_enter_typed_c"); void m_typed(eframe *f) { aot_enter_typed_c(f); }
void m_xcall(xframe *f) __asm__("_aot_xcall"); void aot_xcall(xframe *f) { m_xcall(f); }

static int failed;
static void check(const char *what, int ok) { printf("%s %s\n", ok ? "ok  " : "FAIL", what); failed |= !ok; }

/* the lifted invokes: arm64 gets the block in x0, a rect in d0..d3, the result's address in x8 */
static R got;
static u64 got_blk;
static void lifted(cpu_t *c, u32 e) {
    got = (R){c->v[0].df[0], c->v[1].df[0], c->v[2].df[0], c->v[3].df[0]};
    got_blk = c->x[0];
    if (e) { c->x[0] = 1; return; }
    A r = {{got.x, got.y, got.w, got.h, 5, 6}};
    memcpy((void *)c->x[8], &r, sizeof r);
    c->x[0] = 0xbad;
}
typedef struct { void (*fn)(cpu_t *, u32); u64 entry; const char *enc; void *sig; } te;
#define RECT "{CGRect={CGPoint=dd}{CGSize=dd}}"
__attribute__((used)) te t_xf = {lifted, 0, "{CGAffineTransform=dddddd}40@?0" RECT "8", 0};
__attribute__((used)) te t_bool = {lifted, 1, "B40@?0" RECT "8", 0};
void n_xf(void), n_bool(void);
__asm__(".intel_syntax noprefix\n"
        "n_xf: lea r11, [rip + t_xf]\n .byte 0xe9\n .long _aot_enter_typed - . - 4\n"
        "n_bool: lea r11, [rip + t_bool]\n .byte 0xe9\n .long _aot_enter_typed - . - 4\n"
        ".att_syntax prefix\n");

static u64 armstack[8192] __attribute__((aligned(16)));
static cpu_t *arm_call(blk *b, void *x8) {
    cpu_t *c = aot_cpu();
    memset(&got, 0, sizeof got);
    got_blk = 0;
    memset(c->x, 0, sizeof c->x);
    c->sp = (u64)&armstack[4096];
    c->x[0] = (u64)b;
    c->x[8] = (u64)x8;
    for (int i = 0; i < 4; i++) c->v[i].df[0] = i + 1;
    aot_icall_sret(c, (u64)b->invoke);
    return c;
}
static int rect_ok(blk *b) { return got.x == 1 && got.y == 2 && got.w == 3 && got.h == 4 && got_blk == (u64)b; }

int main(void) {
    setvbuf(stdout, 0, _IONBF, 0);
    /* room behind the block: a result written over it must not hit anything else */
    struct { blk b; u64 pad[8]; } s = {{0, 0x50000000, 0, n_xf, 0}}, was = s;
    A r;
    memset(&r, 0xaa, sizeof r);
    arm_call(&s.b, &r);
    check("a block returning a transform gets itself and the rect", rect_ok(&s.b));
    check("the transform is in the caller's buffer", !memcmp(&r, &(A){{1, 2, 3, 4, 5, 6}}, sizeof r));
    check("the block isn't written to", !memcmp(&s, &was, sizeof s));

    /* x8 may be a stack address that has nothing to do with the call: the signature decides */
    s.b.invoke = n_bool;
    memset(&r, 0xaa, sizeof r), was.b = s.b;
    A untouched = r;
    cpu_t *c = arm_call(&s.b, &r);
    check("a block returning a BOOL, x8 set by chance: itself and the rect", rect_ok(&s.b) && c->x[0] == 1);
    check("nothing is written through x8", !memcmp(&r, &untouched, sizeof r) && !memcmp(&s, &was, sizeof s));
    return failed;
}
