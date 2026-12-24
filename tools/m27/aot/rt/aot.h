/* Shared header for lifted code and the m27aot runtime (x86_64). */
#ifndef AOT_H
#define AOT_H
#include <stdint.h>
#include <stddef.h>

typedef uint8_t u8;
typedef uint16_t u16;
typedef uint32_t u32;
typedef uint64_t u64;
typedef int8_t i8;
typedef int16_t i16;
typedef int32_t i32;
typedef int64_t i64;
typedef unsigned __int128 u128;
typedef __int128 i128;

typedef u8 v16u8 __attribute__((vector_size(16)));
typedef u16 v8u16 __attribute__((vector_size(16)));
typedef u32 v4u32 __attribute__((vector_size(16)));
typedef u64 v2u64 __attribute__((vector_size(16)));
typedef float v4f32 __attribute__((vector_size(16)));
typedef double v2f64 __attribute__((vector_size(16)));

typedef union v128 {
    u128 q;
    u64 d[2];
    u32 s[4];
    u16 h[8];
    u8 b[16];
    float f[4];
    double df[2];
    v16u8 vb;
    v8u16 vh;
    v4u32 vs;
    v2u64 vd;
    v4f32 vf;
    v2f64 vdf;
} __attribute__((aligned(16))) v128;

/* Per-thread arm64 register file. Offsets are used by aot_x86.s: keep in sync. */
typedef struct cpu {
    u64 x[31];      /* 0 */
    u64 sp;         /* 248 */
    v128 v[32];     /* 256 */
    u64 fpcr, fpsr; /* 768 */
    u64 tpidr;      /* 784 */
    u64 excl_addr, excl_val, excl_val2;
    u64 xwords;     /* 816: stack argument words of the call about to be made, 0 = not known to be more than XSTACK_MIN */
    /* runtime bookkeeping */
    u64 stack_lo, stack_hi;
    u64 depth;
    u64 nzcv; /* flags across unit boundaries: N<<3 | Z<<2 | C<<1 | V */
    /* exceptions (aot_eh.c): the x86 -> arm entries that are active on this thread, innermost first */
    struct erec *erec;
    /* setjmp (aot_rt.c): the x86 side of this thread's jmp_bufs */
    struct sjtab *sjtab;
} cpu_t;

/* A lifted frame does not unwind natively: after every call it looks at CEXC(c) and, if an exception (an
 * _Unwind_Exception) is parked there, lets aot_eh_unwind land on the call site's landing pad or pop the arm
 * frame. The word sits just before the cpu_t (aot_cpu allocates CPU_PRE bytes in front): the check is in
 * the code after every call, and at -8 it is three bytes shorter than a field past the registers. */
#define CPU_PRE 64
#define CEXC(c) (((u64 *)(c))[-1])
#define EXC __builtin_expect(CEXC(c) != 0, 0)
/* key: the call's address - image base (or its unwind range's start), bit 0 set when the site has no
 * landing pad. Returns 1 to land (x0, x1 = exception, selector; CEXC clear), 0 after popping the frame. */
int aot_eh_unwind(cpu_t *c, u64 key);

/* Go programs only (an image with __go_buildinfo; Program::go). Go branches to pcs it saved itself (gobuf.pc: the
 * return site of the morestack call, of a goroutine's last call), which are no function starts. Such a branch is a
 * pending jump: CEXC(c) holds AOT_JUMP and CJMP(c) the target, and the lifted frames return one by one until the one
 * whose call returns there takes it (aot_go_after). If none does, the x86 -> arm entry dispatches it (the unit of the
 * pc entered at AOT_RESUME, which continues at the return site in CJMP(c)). A `ret` to another pc than the native
 * caller's return site is one too: Go's gogo sets lr. */
#define AOT_JUMP 1ull
#define CJMP(c) (((u64 *)(c))[-2])
/* set while aot_swlayout.c asks a value witness of the program what its own rule is: aot_swhook.c stays out of that call */
#define CTRY(c) (((u64 *)(c))[-3])
#define AOT_RESUME 0xffffffffu
/* key: the call's address - image base, bit 0 set when the site has no landing pad; ret: its return site.
 * 1: land on the pad, 2: go on at the return site, 0: return. */
int aot_go_after(cpu_t *c, u64 key, u64 ret);
void aot_bad_resume(cpu_t *c);
int aot_is_go(void);
/* after an x86 -> arm entry's function returned: what is left to run (pending jumps, returns to frames that are gone) */
void aot_go_leave(cpu_t *c);
void aot_eh_init(void);

/* One per active x86 -> arm entry, in aot_enter_c's frame. Lifted code below it called out with the callee-
 * saved registers that the entry then saved: an unwind through that outer call starts from them. */
typedef struct erec {
    struct erec *prev;
    u64 efp;       /* 8: rbp of the aot_enter frame (the unwind rule of aot_xcall reads it: aot_eh.c) */
    const u64 *x;  /* x19..x30 */
    const u64 *d;  /* d8..d15 */
    u64 sp;
    u64 depth;     /* c->depth outside it */
} erec;

#define FSAVE (c->nzcv = (N << 3) | (Z << 2) | (C << 1) | V)
#define FLOAD do { u64 _f = c->nzcv; N = (_f >> 3) & 1; Z = (_f >> 2) & 1; C = (_f >> 1) & 1; V = _f & 1; } while (0)

/* Guest memory access: unaligned, may alias anything. */
typedef u8 __attribute__((may_alias, aligned(1))) a_u8;
typedef u16 __attribute__((may_alias, aligned(1))) a_u16;
typedef u32 __attribute__((may_alias, aligned(1))) a_u32;
typedef u64 __attribute__((may_alias, aligned(1))) a_u64;
typedef u128 __attribute__((may_alias, aligned(1))) a_u128;
#define M8(a) (*(a_u8 *)(uintptr_t)(a))
#define M16(a) (*(a_u16 *)(uintptr_t)(a))
#define M32(a) (*(a_u32 *)(uintptr_t)(a))
#define M64(a) (*(a_u64 *)(uintptr_t)(a))
#define M128(a) (*(a_u128 *)(uintptr_t)(a))

/* Original image base (the Mach-O header of the recompiled binary). */
extern char __aot_img[] __attribute__((visibility("hidden")));
#define IMG(off) ((u64)(uintptr_t)(__aot_img + (off)))

#define MUSTTAIL __attribute__((musttail))

#define ROR64(v, n) ({ u64 _v = (v); u32 _n = (n) & 63; _n ? (_v >> _n) | (_v << (64 - _n)) : _v; })
#define ROR32(v, n) ({ u32 _v = (v); u32 _n = (n) & 31; _n ? (_v >> _n) | (_v << (32 - _n)) : _v; })

#define ADDS64(a, b) ({ u64 _a = (a), _b = (b), _r = _a + _b; N = _r >> 63; Z = _r == 0; C = _r < _a; V = ((_a ^ _r) & (_b ^ _r)) >> 63; _r; })
#define SUBS64(a, b) ({ u64 _a = (a), _b = (b), _r = _a - _b; N = _r >> 63; Z = _r == 0; C = _a >= _b; V = ((_a ^ _b) & (_a ^ _r)) >> 63; _r; })
#define ADDS32(a, b) ({ u32 _a = (a), _b = (b), _r = _a + _b; N = _r >> 31; Z = _r == 0; C = _r < _a; V = ((_a ^ _r) & (_b ^ _r)) >> 31; _r; })
#define SUBS32(a, b) ({ u32 _a = (a), _b = (b), _r = _a - _b; N = _r >> 31; Z = _r == 0; C = _a >= _b; V = ((_a ^ _b) & (_a ^ _r)) >> 31; _r; })
#define ADCS64(a, b) ({ u64 _a = (a), _b = (b); u128 _t = (u128)_a + _b + C; u64 _r = (u64)_t; N = _r >> 63; Z = _r == 0; C = (u32)(_t >> 64); V = ((_a ^ _r) & (_b ^ _r)) >> 63; _r; })
#define ADCS32(a, b) ({ u32 _a = (a), _b = (b); u64 _t = (u64)_a + _b + C; u32 _r = (u32)_t; N = _r >> 31; Z = _r == 0; C = (u32)(_t >> 32); V = ((_a ^ _r) & (_b ^ _r)) >> 31; _r; })
#define LOGS64(e) ({ u64 _r = (e); N = _r >> 63; Z = _r == 0; C = 0; V = 0; _r; })
#define LOGS32(e) ({ u32 _r = (e); N = _r >> 31; Z = _r == 0; C = 0; V = 0; _r; })

#define UDIV64(a, b) ({ u64 _a = (a), _b = (b); _b ? _a / _b : 0; })
#define UDIV32(a, b) ({ u32 _a = (a), _b = (b); _b ? _a / _b : 0; })
#define SDIV64(a, b) ({ i64 _a = (i64)(a), _b = (i64)(b); (u64)(_b == 0 ? 0 : (_b == -1 ? (i64)(0 - (u64)_a) : _a / _b)); })
#define SDIV32(a, b) ({ i32 _a = (i32)(a), _b = (i32)(b); (u32)(_b == 0 ? 0 : (_b == -1 ? (i32)(0 - (u32)_a) : _a / _b)); })

#define CLZ64(v) ({ u64 _v = (v); _v ? (u64)__builtin_clzll(_v) : 64; })
#define CLZ32(v) ({ u32 _v = (v); _v ? (u32)__builtin_clz(_v) : 32; })
/* its own name for v: CLZ64's _v would be initialized with itself */
#define CLS64(v) ({ u64 _s = (v); CLZ64(_s ^ (u64)((i64)_s >> 1)) - 1; })
#define CLS32(v) ({ u32 _s = (v); CLZ32(_s ^ (u32)((i32)_s >> 1)) - 1; })
#define REV16_64(v) ({ u64 _v = (v); ((_v & 0x00ff00ff00ff00ffull) << 8) | ((_v >> 8) & 0x00ff00ff00ff00ffull); })
#define REV16_32(v) ({ u32 _v = (v); ((_v & 0x00ff00ffu) << 8) | ((_v >> 8) & 0x00ff00ffu); })
#define REV32_64(v) ({ u64 _v = (v); ((u64)__builtin_bswap32((u32)(_v >> 32)) << 32) | __builtin_bswap32((u32)_v); })

#define AOT_AMAX(T, p, v, CMP) ({ T *_p = (p); T _v = (v); T _o = __atomic_load_n(_p, __ATOMIC_RELAXED); \
    while (!__atomic_compare_exchange_n(_p, &_o, (_v CMP _o) ? _v : _o, 1, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST)) {} _o; })

#define SETS(d, e) do { float _t = (e); c->v[d].q = 0; c->v[d].f[0] = _t; } while (0)
#define SETD(d, e) do { double _t = (e); c->v[d].q = 0; c->v[d].df[0] = _t; } while (0)

#define FCMP(a, b) do { double _a = (a), _b = (b); \
    if (_a != _a || _b != _b) { N = 0; Z = 0; C = 1; V = 1; } \
    else if (_a == _b) { N = 0; Z = 1; C = 1; V = 0; } \
    else if (_a < _b) { N = 1; Z = 0; C = 0; V = 0; } \
    else { N = 0; Z = 0; C = 1; V = 0; } } while (0)

/* AArch64 FMAX/FMIN: NaN if either is NaN. */
/* To the nearest integer, ties away from zero, in every rounding mode (FRINTA, FCVTA*). The compiler makes __builtin_round
 * trunc(x + 0.49999999999999994), an addition that rounds the way the program has set: 2.5 went to 2 when rounding down. */
static inline double ROUNDA(double x) { double t = __builtin_trunc(x); return __builtin_fabs(x - t) >= 0.5 ? t + __builtin_copysign(1, x) : t; }
static inline float ROUNDAf(float x) { float t = __builtin_truncf(x); return __builtin_fabsf(x - t) >= 0.5f ? t + __builtin_copysignf(1, x) : t; }
static inline double FMAX(double a, double b) { return (a != a || b != b) ? a + b : (a > b ? a : (a < b ? b : (__builtin_signbit(a) ? b : a))); }
static inline double FMIN(double a, double b) { return (a != a || b != b) ? a + b : (a < b ? a : (a > b ? b : (__builtin_signbit(a) ? a : b))); }
static inline float FMAXf(float a, float b) { return (a != a || b != b) ? a + b : (a > b ? a : (a < b ? b : (__builtin_signbit(a) ? b : a))); }
static inline float FMINf(float a, float b) { return (a != a || b != b) ? a + b : (a < b ? a : (a > b ? b : (__builtin_signbit(a) ? a : b))); }

/* AArch64 FMAXNM/FMINNM: a single NaN operand yields the other operand. */
static inline double FMAXNM(double a, double b) { return a != a ? b : (b != b ? a : FMAX(a, b)); }
static inline double FMINNM(double a, double b) { return a != a ? b : (b != b ? a : FMIN(a, b)); }
static inline float FMAXNMf(float a, float b) { return a != a ? b : (b != b ? a : FMAXf(a, b)); }
static inline float FMINNMf(float a, float b) { return a != a ? b : (b != b ? a : FMINf(a, b)); }

/* Saturating float -> int conversions (round toward zero), NaN -> 0, like FCVTZ*. */
static inline u64 FCVTZS64(double d) { if (d != d) return 0; if (d >= 9223372036854775808.0) return 0x7fffffffffffffffull; if (d < -9223372036854775808.0) return 0x8000000000000000ull; return (u64)(i64)d; }
static inline u32 FCVTZS32(double d) { if (d != d) return 0; if (d >= 2147483648.0) return 0x7fffffffu; if (d < -2147483648.0) return 0x80000000u; return (u32)(i32)d; }
static inline u64 FCVTZU64(double d) { if (d != d || d <= -1.0) return 0; if (d >= 18446744073709551616.0) return ~0ull; return d < 0 ? 0 : (u64)d; }
static inline u32 FCVTZU32(double d) { if (d != d || d <= -1.0) return 0; if (d >= 4294967296.0) return ~0u; return d < 0 ? 0 : (u32)d; }

static inline v16u8 SPLAT_u8(u8 x) { return (v16u8){x,x,x,x,x,x,x,x,x,x,x,x,x,x,x,x}; }
static inline v8u16 SPLAT_u16(u16 x) { return (v8u16){x,x,x,x,x,x,x,x}; }
static inline v4u32 SPLAT_u32(u32 x) { return (v4u32){x,x,x,x}; }
static inline v2u64 SPLAT_u64(u64 x) { return (v2u64){x,x}; }

/* runtime entry points used by lifted code */
void aot_icall(cpu_t *c, u64 target);
void aot_icall_sret(cpu_t *c, u64 target);
/* generated per binary (bridge.rs emit_regarg): runs the call if target is one of the register-argument entry points
 * (objc_release_x8 ...) the binary imports, else returns 0 */
int aot_regarg_call(cpu_t *c, u64 target);
void aot_unsup(cpu_t *c, u64 pc, u32 word, const char *what) __attribute__((cold));
void aot_bad_branch(cpu_t *c, u64 pc, u64 target) __attribute__((cold));
void aot_fell(cpu_t *c, u64 pc) __attribute__((cold));
void aot_brk(cpu_t *c, u64 pc, u32 imm) __attribute__((cold));
u32 aot_svc(cpu_t *c);
u64 aot_tsd_base(void);
u64 aot_cntvct(void);
u64 aot_cntfrq(void);
u64 aot_fpcr_get(cpu_t *c);
void aot_fpcr_set(cpu_t *c, u64 v);
u64 aot_fpsr_get(cpu_t *c);
void aot_fpsr_set(cpu_t *c, u64 v);
extern const u32 aot_cp_zero; /* what a translated read of an arm64-only comm page field sees */
void aot_dczva(u64 a);
u32 aot_crc32(u32 crc, u64 v, u32 sz, u32 castagnoli);
u64 aot_pacga(u64 a, u64 b);
void aot_vinterp(cpu_t *c, u32 w);
void aot_crypto(cpu_t *c, u32 op, u32 rd, u32 rn, u32 rm);

/* outgoing call frame for aot_xcall (offsets used by aot_x86.s) */
typedef struct xframe {
    u64 gpr[6];      /* 0: rdi rsi rdx rcx r8 r9 */
    u64 rax;         /* 48 */
    u64 r12, r13, r14; /* 56 64 72 */
    u64 target;      /* 80 */
    u64 nstack;      /* 88 */
    u64 *stack;      /* 96 */
    erec *erec;      /* 104: c->erec, the entry this call was made under */
    v128 xmm[8];     /* 112 */
    u64 orax, ordx, orcx, or8; /* 240 */
    u64 or12, or13, or14; /* 272 */
    u64 exc;         /* 296: set when the call ended in an exception instead of returning; the o* fields
                      * are then not written. The caller parks it in CEXC(c) and returns */
    v128 oxmm[4];    /* 304 */
} xframe;
void aot_xcall(xframe *f);
void aot_call_generic(cpu_t *c, u64 target);
int aot_is_entry(u64 target);
/* aot_abi.c: before a call to a native async function: fn(arg, registers) when it goes back to its continuation, before
 * that runs. The registers: the results in rdi, rsi, rdx, rcx, r8, r9, then rax, then r13, the error of a throwing one. */
enum { AOT_BACK_ERROR = 7 };
void aot_when_back(cpu_t *c, void (*fn)(void *arg, u64 *regs), void *arg);
int aot_typed_stub_call(cpu_t *c, u64 target);
int aot_find_fn(u64 addr, void (**fn)(cpu_t *, u32), u32 *entry);

/* incoming frame built by aot_enter (offsets used by aot_x86.s) */
typedef struct eframe {
    u64 gpr[6];      /* 0 */
    u64 rax;         /* 48 */
    u64 r12, r13, r14; /* 56 64 72 */
    void (*fn)(cpu_t *, u32); /* 80 */
    u64 entry;       /* 88 */
    u64 *rsp;        /* 96: points at the return address */
    u64 pad0;        /* 104 */
    v128 xmm[8];     /* 112 */
    u64 orax, ordx, orcx, or8; /* 240 */
    u64 or12, or13, or14, pad1; /* 272 */
    v128 oxmm[4];    /* 304 */
    u64 rbx, r15;    /* 368: the caller's, with r12..r14 above every callee-saved register an unwind out of
                      * lifted code has to give back (aot_eh.c) */
    u64 exc;         /* 384: an exception left the lifted code: aot_enter resumes its unwind */
    u64 pop;         /* 392: bytes aot_enter pops after the return address (aot_pop.h); 0: a plain `ret` */
} eframe;

cpu_t *aot_cpu(void);

#endif

/* FRECPE / FRSQRTE / FRECPS / FRSQRTS, following the Arm ARM pseudocode (FPRecipEstimate, FPRSqrtEstimate,
 * RecipEstimate, RecipSqrtEstimate) with FPCR.FZ = 0, DN = 0 and round to nearest. N is 32 or 64. */
static inline u64 aot_recip_est9(u64 a) { a = a * 2 + 1; u64 b = (1ull << 19) / a; return (b + 1) / 2; }
static inline u64 aot_rsqrt_est9(u64 a) {
    if (a < 256) a = a * 2 + 1; else { a = (a >> 1) << 1; a = (a + 1) * 2; }
    u64 b = 512;
    while (a * (b + 1) * (b + 1) < (1ull << 28)) b++;
    return (b + 1) / 2;
}
static inline u64 aot_frecpe(u64 op, int n) {
    int ebits = n == 32 ? 8 : 11, fbits = n == 32 ? 23 : 52;
    u64 sign = op >> (n - 1) & 1, emask = (1ull << ebits) - 1, fmask = (1ull << fbits) - 1;
    long exp = (long)(op >> fbits & emask);
    u64 frac = (op & fmask) << (52 - fbits);
    u64 sbit = sign << (n - 1);
    if (exp == (long)emask) {
        if (frac) return op | (1ull << (fbits - 1)); /* NaN: quiet it */
        return sbit;                               /* inf -> 0 */
    }
    if (exp == 0 && frac == 0) return sbit | (emask << fbits); /* 0 -> inf */
    /* |x| < 2^-128 (single) / 2^-1024 (double): the result overflows, to infinity under round to nearest */
    if (exp == 0 && !(frac >> 51) && !(frac >> 50 & 1)) return sbit | (emask << fbits);
    if (exp == 0) {
        if (!(frac >> 51)) { exp = -1; frac = (frac << 2) & ((1ull << 52) - 1); }
        else frac = (frac << 1) & ((1ull << 52) - 1);
    }
    u64 scaled = (1ull << 8) | (frac >> 44);
    long rexp = (n == 32 ? 253 : 2045) - exp;
    u64 est = aot_recip_est9(scaled);
    u64 f = (est & 0xff) << 44;
    if (rexp == 0) f = (1ull << 51) | (f >> 1);
    else if (rexp == -1) { f = (1ull << 50) | (f >> 2); rexp = 0; }
    return sbit | ((u64)rexp & emask) << fbits | (f >> (52 - fbits));
}
static inline u64 aot_frsqrte(u64 op, int n) {
    int ebits = n == 32 ? 8 : 11, fbits = n == 32 ? 23 : 52;
    u64 sign = op >> (n - 1) & 1, emask = (1ull << ebits) - 1, fmask = (1ull << fbits) - 1;
    long exp = (long)(op >> fbits & emask);
    u64 frac = (op & fmask) << (52 - fbits);
    if (exp == (long)emask && frac) return op | (1ull << (fbits - 1));      /* NaN */
    if (exp == 0 && frac == 0) return (sign << (n - 1)) | (emask << fbits); /* +-0 -> +-inf */
    if (sign) return (emask << fbits) | (1ull << (fbits - 1));              /* negative -> default NaN */
    if (exp == (long)emask) return 0;                                       /* +inf -> +0 */
    if (exp == 0) {
        while (!(frac >> 51)) { frac = (frac << 1) & ((1ull << 52) - 1); exp--; }
        frac = (frac << 1) & ((1ull << 52) - 1);
    }
    u64 scaled = (exp & 1) == 0 ? ((1ull << 8) | (frac >> 44)) : ((1ull << 7) | (frac >> 45));
    long num = (n == 32 ? 380 : 3068) - exp;
    long rexp = num >= 0 ? num / 2 : -((-num + 1) / 2);
    u64 est = aot_rsqrt_est9(scaled);
    return ((u64)rexp & emask) << fbits | (est & 0xff) << (fbits - 8);
}
static inline u32 FRECPE32(u32 x) { return (u32)aot_frecpe(x, 32); }
static inline u64 FRECPE64(u64 x) { return aot_frecpe(x, 64); }
static inline u32 FRSQRTE32(u32 x) { return (u32)aot_frsqrte(x, 32); }
static inline u64 FRSQRTE64(u64 x) { return aot_frsqrte(x, 64); }
static inline float FRECPSf(float a, float b) {
    if ((__builtin_isinf(a) && b == 0) || (a == 0 && __builtin_isinf(b))) return 2.0f;
    return __builtin_fmaf(-a, b, 2.0f);
}
static inline double FRECPS(double a, double b) {
    if ((__builtin_isinf(a) && b == 0) || (a == 0 && __builtin_isinf(b))) return 2.0;
    return __builtin_fma(-a, b, 2.0);
}
static inline float FRSQRTSf(float a, float b) {
    if ((__builtin_isinf(a) && b == 0) || (a == 0 && __builtin_isinf(b))) return 1.5f;
    /* (3 - a*b) / 2 rounded once: halve the larger operand (exact unless it is denormal, when a*b cannot matter) */
    if (__builtin_fabsf(a) >= __builtin_fabsf(b)) a *= 0.5f; else b *= 0.5f;
    return __builtin_fmaf(-a, b, 1.5f);
}
static inline double FRSQRTS(double a, double b) {
    if ((__builtin_isinf(a) && b == 0) || (a == 0 && __builtin_isinf(b))) return 1.5;
    if (__builtin_fabs(a) >= __builtin_fabs(b)) a *= 0.5; else b *= 0.5;
    return __builtin_fma(-a, b, 1.5);
}

/* IEEE half <-> single/double, as FCVT does with FPCR.AHP = 0, DN = 0, round to nearest even. */
static inline double H2F(u16 h) {
    u32 s = h >> 15, e = h >> 10 & 0x1f, f = h & 0x3ff;
    double m;
    if (e == 0x1f) {
        union { u64 u; double d; } r;
        r.u = (u64)s << 63 | 0x7ffull << 52 | (f ? (1ull << 51) | (u64)f << 42 : 0);
        return r.d;
    }
    m = e ? __builtin_ldexp((double)(f | 0x400), (int)e - 25) : __builtin_ldexp((double)f, -24);
    return s ? -m : m;
}
static inline u16 D2H(double d) {
    union { double d; u64 u; } v = { d };
    u16 s = (u16)(v.u >> 63) << 15;
    if (d != d) return s | 0x7e00 | (u16)(v.u >> 42 & 0x1ff);
    double a = __builtin_fabs(d);
    if (a >= 65520.0) return s | 0x7c00;
    if (a < 0x1p-14) return s | (u16)__builtin_roundeven(a * 0x1p24);
    int e;
    (void)__builtin_frexp(a, &e);
    double r = __builtin_roundeven(__builtin_ldexp(a, 11 - e));
    if (r >= 2048.0) { r = 1024.0; e++; }
    return s | (u16)((e - 1 + 15) << 10) | (u16)((u32)r - 1024);
}

/* AOT_PROBE support: dump registers and the frame at an arm pc */
void aot_probe(cpu_t *c, u64 pc);
