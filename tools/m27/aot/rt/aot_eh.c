/* m27aot runtime: C++ and Objective-C exceptions through lifted code.
 *
 * Lifted functions are plain C compiled without unwind tables, and what a handler needs (the arm registers,
 * the arm stack) is in cpu_t, not in the native frame. So the system unwinder never walks lifted frames.
 * An exception is converted at the two places where lifted code meets x86 code:
 *
 *   aot_xcall (arm -> x86) gets an unwind rule and a personality of ours. The rule says its caller is the
 *     caller of the aot_enter this lifted code was entered through, so the unwinder steps over all the
 *     lifted frames in between at once. The personality answers for them: in the search phase it walks the
 *     arm frames by the arm binary's own tables and says whether one of them has a handler; in the cleanup
 *     phase it always takes the exception, makes aot_xcall return with it, and its caller parks it in CEXC(c).
 *   Lifted code looks at CEXC(c) after every call (lift.rs eh_check) and calls aot_eh_unwind, which lands on
 *     the landing pad of that call site if the arm LSDA has a cleanup or a matching handler there, and
 *     otherwise pops the arm frame so the lifted function can return to the next check.
 *   aot_enter (x86 -> arm) gets a plain unwind rule. When lifted code comes back to it with the exception
 *     still parked, it calls _Unwind_Resume, and the unwind goes on in the x86 frames above.
 *
 * Throwing needs nothing: __cxa_throw, objc_exception_throw, the rethrows and begin/end catch are x86
 * functions lifted code calls like any other. A cleanup's _Unwind_Resume is lifted as "park it again".
 *
 * The arm tables (__unwind_info, __eh_frame, __gcc_except_tab) are read from the mapped image: m27aot drops
 * their section headers, so that nothing takes them for x86 unwind info, but leaves the bytes. The landing-pad
 * search is the Itanium C++ personality (libc++abi's scan_eh_tab) run on arm addresses; Objective-C uses the
 * same tables and the same type matching through the vtable of its type records. */
#include "aot.h"
#include <dlfcn.h>
#include <stdlib.h>
#include <string.h>

void aot_err(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
extern const u64 aot_eh_sect[4] __attribute__((visibility("hidden"))); /* {offset, size} of __unwind_info, __eh_frame */
extern const char aot_name[] __attribute__((visibility("hidden")));
extern char aot_xcall_start[] __asm__("_aot_xcall"), aot_xcall_land[], aot_xcall_end[];
extern char aot_enter_start[] __asm__("_aot_enter"), aot_enter_end[];
extern char aot_enter_typed_start[] __asm__("_aot_enter_typed"), aot_enter_typed_end[];

/* the Itanium unwind interface (libunwind in libSystem) */
struct _Unwind_Exception {
    u64 exception_class;
    void (*exception_cleanup)(int, struct _Unwind_Exception *);
    u64 private_1, private_2;
};
struct _Unwind_Context;
enum { UA_SEARCH = 1, UA_CLEANUP = 2, UA_HANDLER_FRAME = 4, UA_FORCE = 8 };
enum { URC_FATAL_PHASE1 = 3, URC_HANDLER_FOUND = 6, URC_INSTALL_CONTEXT = 7, URC_CONTINUE_UNWIND = 8 };
extern u64 _Unwind_GetGR(struct _Unwind_Context *, int);
extern void _Unwind_SetGR(struct _Unwind_Context *, int, u64);
extern void _Unwind_SetIP(struct _Unwind_Context *, u64);
/* registers one FDE with the unwinder (Darwin's meaning; elsewhere it takes a whole section) */
extern void __register_frame(const void *fde);

static int eh_trace;
#define TRACE(...) do { if (__builtin_expect(eh_trace, 0)) aot_err(__VA_ARGS__); } while (0)

static void eh_die(const char *what, u64 off) __attribute__((noreturn));
static void eh_die(const char *what, u64 off) {
    aot_err("m27aot[%s]: exception: %s at arm+0x%llx\n", aot_name, what, (unsigned long long)off);
    abort();
}

/* ---------- little-endian readers ---------- */

static u32 r32(const u8 *p) { u32 v; memcpy(&v, p, 4); return v; }
static u16 r16(const u8 *p) { u16 v; memcpy(&v, p, 2); return v; }
static u64 r64(const u8 *p) { u64 v; memcpy(&v, p, 8); return v; }
static u64 uleb(const u8 **pp) {
    const u8 *p = *pp;
    u64 v = 0;
    int sh = 0;
    u8 b;
    do {
        b = *p++;
        if (sh < 64) v |= (u64)(b & 0x7f) << sh;
        sh += 7;
    } while (b & 0x80);
    *pp = p;
    return v;
}
static i64 sleb(const u8 **pp) {
    const u8 *p = *pp;
    u64 v = 0;
    int sh = 0;
    u8 b;
    do {
        b = *p++;
        if (sh < 64) v |= (u64)(b & 0x7f) << sh;
        sh += 7;
    } while (b & 0x80);
    if (sh < 64 && (b & 0x40)) v |= ~0ull << sh;
    *pp = p;
    return (i64)v;
}
/* A DW_EH_PE_* encoded pointer, as libc++abi's readEncodedPointer: 0 stays 0, pc-relative is relative to
 * the field, indirect loads through the result. Returns 0 for an encoding the tables do not use. */
static u64 enc_ptr(const u8 **pp, u8 enc) {
    const u8 *p = *pp;
    u64 v;
    if (enc == 0xff) return 0;
    switch (enc & 0x0f) {
    case 0x00: case 0x04: case 0x0c: v = r64(p); p += 8; break;
    case 0x01: v = uleb(&p); break;
    case 0x02: v = r16(p); p += 2; break;
    case 0x03: v = r32(p); p += 4; break;
    case 0x09: v = (u64)sleb(&p); break;
    case 0x0a: v = (u64)(i64)(i16)r16(p); p += 2; break;
    case 0x0b: v = (u64)(i64)(i32)r32(p); p += 4; break;
    default: return 0;
    }
    if (v && (enc & 0x70) == 0x10) v += (u64)(uintptr_t)*pp;
    if (v && (enc & 0x80)) v = r64((const u8 *)(uintptr_t)v);
    *pp = p;
    return v;
}

/* ---------- the arm image's unwind tables ---------- */

/* arm registers during an unwind: x0..x30, sp, d8..d15, and the pc (a return address, 0 at an entry) */
typedef struct areg {
    u64 x[32]; /* [31] = sp */
    u64 d[8];
    u64 pc;
} areg;

enum { MODE_MASK = 0x0f000000, MODE_FRAMELESS = 0x02000000, MODE_DWARF = 0x03000000, MODE_FRAME = 0x04000000 };

/* The __unwind_info range holding image offset off: its start, compact encoding and LSDA (image offset, 0 if
 * none). The same two-level lookup as libunwind's. */
static int eh_lookup(u64 off, u64 *start, u32 *enc, u64 *lsda) {
    if (!aot_eh_sect[1]) return 0;
    const u8 *u = (const u8 *)IMG(aot_eh_sect[0]);
    u32 ceo = r32(u + 4), cec = r32(u + 8), io = r32(u + 20), ic = r32(u + 24);
    if (r32(u) != 1 || ic < 2) return 0;
    const u8 *ix = u + io;
    if (off < r32(ix) || off >= r32(ix + 12 * (ic - 1))) return 0;
    u32 lo = 0, hi = ic - 1; /* ix[lo].func <= off < ix[hi].func */
    while (hi - lo > 1) {
        u32 mid = (lo + hi) / 2;
        if (r32(ix + 12 * mid) <= off) lo = mid;
        else hi = mid;
    }
    u32 first = r32(ix + 12 * lo), pg = r32(ix + 12 * lo + 4);
    if (!pg) return 0;
    const u8 *p = u + pg;
    u32 kind = r32(p), eo = r16(p + 4), n = r16(p + 6), fo, e;
    if (!n) return 0;
    u32 a = 0, b = n; /* entry a starts at or before off */
    if (kind == 2) {
        const u8 *t = p + eo;
        if (off < r32(t)) return 0;
        while (b - a > 1) {
            u32 mid = (a + b) / 2;
            if (r32(t + 8 * mid) <= off) a = mid;
            else b = mid;
        }
        fo = r32(t + 8 * a);
        e = r32(t + 8 * a + 4);
    } else if (kind == 3) {
        const u8 *t = p + eo;
        u32 rel = (u32)off - first;
        if (rel < (r32(t) & 0xffffff)) return 0;
        while (b - a > 1) {
            u32 mid = (a + b) / 2;
            if ((r32(t + 4 * mid) & 0xffffff) <= rel) a = mid;
            else b = mid;
        }
        u32 w = r32(t + 4 * a), k = w >> 24;
        fo = first + (w & 0xffffff);
        if (k < cec) e = r32(u + ceo + 4 * k);
        else if (k - cec < r16(p + 10)) e = r32(p + r16(p + 8) + 4 * (k - cec));
        else return 0;
    } else return 0;
    *start = fo;
    *enc = e;
    *lsda = 0;
    /* LSDAs of this first-level page: (function offset, LSDA offset), sorted */
    u32 l0 = r32(ix + 12 * lo + 8), l1 = r32(ix + 12 * (lo + 1) + 8);
    u32 x = 0, y = l1 > l0 ? (l1 - l0) / 8 : 0;
    while (x < y) {
        u32 mid = (x + y) / 2, f = r32(u + l0 + 8 * mid);
        if (f == fo) {
            *lsda = r32(u + l0 + 8 * mid + 4);
            break;
        }
        if (f < fo) x = mid + 1;
        else y = mid;
    }
    return 1;
}

/* A register's rule in a CFI row. */
typedef struct { u8 how; i64 v; } cfi_rule; /* 0 unchanged, 1 saved at CFA+v, 2 is CFA+v, 3 is register v */
typedef struct {
    u32 cfa_reg;
    i64 cfa_off;
    cfi_rule r[96]; /* DWARF numbers: 0..30 x, 31 sp, 64..95 v */
} cfi_row;

/* Run CFI instructions [p, end) on row up to code offset target. Returns 0 on something not handled. */
static int cfi_run(const u8 *p, const u8 *end, cfi_row *row, const cfi_row *init, u64 target, u64 ca, i64 da) {
    cfi_row stack[4];
    int depth = 0;
    u64 loc = 0;
    while (p < end) {
        u8 op = *p++;
        u64 reg, adv = 0;
        int moved = 0;
        switch (op >> 6) {
        case 1: adv = op & 0x3f; moved = 1; break;
        case 2:
            reg = op & 0x3f;
            row->r[reg] = (cfi_rule){1, (i64)uleb(&p) * da};
            continue;
        case 3:
            reg = op & 0x3f;
            row->r[reg] = init ? init->r[reg] : (cfi_rule){0, 0};
            continue;
        }
        if (!moved) switch (op) {
        case 0x00: continue;
        case 0x02: adv = *p++; moved = 1; break;
        case 0x03: adv = r16(p); p += 2; moved = 1; break;
        case 0x04: adv = r32(p); p += 4; moved = 1; break;
        case 0x05: reg = uleb(&p); if (reg >= 96) return 0; row->r[reg] = (cfi_rule){1, (i64)uleb(&p) * da}; continue;
        case 0x06: reg = uleb(&p); if (reg >= 96) return 0; row->r[reg] = init ? init->r[reg] : (cfi_rule){0, 0}; continue;
        case 0x07: case 0x08: reg = uleb(&p); if (reg >= 96) return 0; row->r[reg] = (cfi_rule){0, 0}; continue;
        case 0x09: reg = uleb(&p); if (reg >= 96) return 0; row->r[reg] = (cfi_rule){3, (i64)uleb(&p)}; continue;
        case 0x0a: if (depth == 4) return 0; stack[depth++] = *row; continue;
        case 0x0b: if (!depth) return 0; *row = stack[--depth]; continue;
        case 0x0c: row->cfa_reg = (u32)uleb(&p); row->cfa_off = (i64)uleb(&p); continue;
        case 0x0d: row->cfa_reg = (u32)uleb(&p); continue;
        case 0x0e: row->cfa_off = (i64)uleb(&p); continue;
        case 0x11: reg = uleb(&p); if (reg >= 96) return 0; row->r[reg] = (cfi_rule){1, sleb(&p) * da}; continue;
        case 0x12: row->cfa_reg = (u32)uleb(&p); row->cfa_off = sleb(&p) * da; continue;
        case 0x13: row->cfa_off = sleb(&p) * da; continue;
        case 0x14: reg = uleb(&p); if (reg >= 96) return 0; row->r[reg] = (cfi_rule){2, (i64)uleb(&p) * da}; continue;
        case 0x15: reg = uleb(&p); if (reg >= 96) return 0; row->r[reg] = (cfi_rule){2, sleb(&p) * da}; continue;
        case 0x2d: continue; /* AARCH64_negate_ra_state: return addresses are not signed here */
        case 0x2e: uleb(&p); continue; /* GNU_args_size */
        default: return 0; /* expressions (0x0f, 0x10, 0x16), set_loc: compilers do not emit them for arm64 */
        }
        loc += adv * ca;
        if (loc > target) break;
    }
    return 1;
}

/* Unwind one frame by the FDE at fde (in __eh_frame): r becomes the caller's registers. pc is inside the call. */
static int cfi_step(areg *r, u64 pc, const u8 *fde) {
    u32 len = r32(fde), id = r32(fde + 4);
    if (!len || len == 0xffffffffu || !id) return 0;
    const u8 *fend = fde + 4 + len, *cie = fde + 4 - id;
    u32 clen = r32(cie);
    if (!clen || clen == 0xffffffffu || r32(cie + 4) != 0) return 0;
    const u8 *cend = cie + 4 + clen, *p = cie + 8;
    u8 ver = *p++;
    const char *aug = (const char *)p;
    p += strlen(aug) + 1;
    u64 ca = uleb(&p);
    i64 da = sleb(&p);
    if (ver == 1) p++;
    else uleb(&p); /* return address register: x30 */
    u8 penc = 0x10; /* pc-relative, 8 bytes */
    if (aug[0] == 'z') {
        u64 alen = uleb(&p);
        const u8 *a = p;
        for (const char *s = aug + 1; *s; s++) {
            if (*s == 'R') penc = *a++;
            else if (*s == 'L') a++;
            else if (*s == 'P') { u8 e = *a++; enc_ptr(&a, e & 0x7f); }
        }
        p += alen;
    } else if (aug[0]) return 0;
    cfi_row row, init;
    memset(&row, 0, sizeof row);
    row.cfa_reg = 31;
    if (!cfi_run(p, cend, &row, NULL, ~0ull, ca, da)) return 0;
    init = row;
    p = fde + 8;
    u64 begin = enc_ptr(&p, penc & 0x7f);
    enc_ptr(&p, penc & 0x0f); /* range */
    if (aug[0] == 'z') { u64 alen = uleb(&p); p += alen; }
    if (pc < begin) return 0;
    if (!cfi_run(p, fend, &row, &init, pc - begin, ca, da)) return 0;
    if (row.cfa_reg > 31) return 0;
    u64 cfa = r->x[row.cfa_reg] + (u64)row.cfa_off;
    areg n = *r;
    for (int i = 0; i < 96; i++) {
        const cfi_rule *q = &row.r[i];
        u64 v;
        if (q->how == 0) continue;
        if (q->how == 1) v = M64(cfa + (u64)q->v);
        else if (q->how == 2) v = cfa + (u64)q->v;
        else if (q->v >= 0 && q->v < 32) v = r->x[q->v];
        else return 0;
        if (i < 31) n.x[i] = v;
        else if (i >= 72 && i < 80) n.d[i - 72] = v;
    }
    n.x[31] = cfa;
    n.pc = n.x[30];
    *r = n;
    return 1;
}

/* Unwind one arm frame: r becomes the caller's registers. off is the image offset of the call instruction (or
 * of anything in the same unwind range when the range's rule is not DWARF), enc that range's encoding. */
static int eh_step(areg *r, u64 off, u32 enc) {
    static const u32 pair[9] = {0x1, 0x2, 0x4, 0x8, 0x10, 0x100, 0x200, 0x400, 0x800}; /* x19/x20 .. d14/d15 */
    u32 mode = enc & MODE_MASK;
    if (mode == MODE_DWARF) {
        if (!aot_eh_sect[3] || (enc & 0xffffff) >= aot_eh_sect[3]) return 0;
        return cfi_step(r, IMG(off), (const u8 *)IMG(aot_eh_sect[2] + (enc & 0xffffff)));
    }
    u64 fp = r->x[29], loc;
    if (mode == MODE_FRAME) loc = fp;
    else if (mode == MODE_FRAMELESS) loc = r->x[31] + 16 * (u64)((enc >> 12) & 0xfff);
    else return 0;
    u64 top = loc;
    for (int k = 0; k < 9; k++) {
        if (!(enc & pair[k])) continue;
        u64 a = M64(loc - 8), b = M64(loc - 16);
        loc -= 16;
        if (k < 5) { r->x[19 + 2 * k] = a; r->x[20 + 2 * k] = b; }
        else { r->d[2 * (k - 5)] = a; r->d[2 * (k - 5) + 1] = b; }
    }
    if (mode == MODE_FRAME) {
        r->x[29] = M64(fp);
        r->x[30] = M64(fp + 8);
        r->x[31] = fp + 16;
    } else r->x[31] = top; /* the return address is still in x30 */
    r->pc = r->x[30];
    return 1;
}

/* ---------- the landing-pad search (the Itanium C++ personality, on the arm LSDA) ---------- */

/* libc++abi's __cxa_exception ends in the _Unwind_Exception; the fields before it, by offset from that */
#define CXA(ue, off, T) (*(T *)((u8 *)(ue) + (off)))
enum { CXA_PRIMARY = -88, CXA_TYPE = -80, CXA_SWITCH = -36, CXA_ACTION = -32, CXA_LSDA = -24, CXA_TEMP = -16, CXA_ADJUSTED = -8 };
/* "CLNGC++\0", and with 1 in the low byte a dependent exception (std::rethrow_exception) */
static int cxa_native(u64 cls) { return (cls & ~0xffull) == 0x434c4e47432b2b00ull; }
static void *cxa_thrown(struct _Unwind_Exception *ue) {
    if ((ue->exception_class & 0xff) == 1) return CXA(ue, CXA_PRIMARY, void *);
    return ue + 1;
}
/* catchType->can_catch(thrownType, adjusted): slot 4 of the type_info vtable, for C++ classes and for the
 * Objective-C type records (objc_ehtype_vtable) alike */
static int can_catch(const void *catch_type, const void *thrown_type, void **adjusted) {
    typedef _Bool (*fn)(const void *, const void *, void **);
    return ((fn)(*(void ***)catch_type)[4])(catch_type, thrown_type, adjusted);
}
static const void *ttype_at(const u8 *ttype, u8 enc, u64 index) {
    static const u8 size[16] = {8, 0, 2, 4, 8, 0, 0, 0, 0, 0, 2, 4, 8, 0, 0, 0};
    if (!ttype || !size[enc & 0x0f]) return NULL;
    const u8 *p = ttype - index * size[enc & 0x0f];
    return (const void *)(uintptr_t)enc_ptr(&p, enc);
}

typedef struct eh_hit {
    u64 pad;  /* image offset of the landing pad */
    i64 sel;  /* the selector the landing pad compares: > 0 a catch clause, 0 cleanup, < 0 exception specification */
    void *adjusted;
    const u8 *action, *lsda;
} eh_hit;

/* What the call at image offset off does with exception ue, by the LSDA of its function (which starts at func):
 * 0 nothing (the unwind goes on), 1 cleanup, 2 a handler takes it. */
static int eh_scan(u64 lsda, u64 func, u64 off, struct _Unwind_Exception *ue, eh_hit *h) {
    const u8 *p = (const u8 *)IMG(lsda);
    int native = cxa_native(ue->exception_class);
    h->lsda = p;
    u8 e = *p++;
    u64 lpbase = func;
    if (e != 0xff) {
        u64 v = enc_ptr(&p, e);
        if (!v) return 0;
        lpbase = v - IMG(0);
    }
    u8 tenc = *p++;
    const u8 *ttype = NULL;
    if (tenc != 0xff) {
        u64 o = uleb(&p);
        ttype = p + o;
    }
    u8 cenc = *p++;
    u64 cslen = uleb(&p);
    const u8 *actions = p + cslen;
    u64 ip = off - func;
    while (p < actions) {
        u64 start = enc_ptr(&p, cenc & 0x0f), len = enc_ptr(&p, cenc & 0x0f), pad = enc_ptr(&p, cenc & 0x0f), act = uleb(&p);
        if (ip < start) break; /* sorted */
        if (ip >= start + len) continue;
        if (!pad) return 0;
        h->pad = lpbase + pad;
        h->sel = 0;
        h->adjusted = NULL;
        h->action = NULL;
        if (!act) return 1;
        const u8 *a = actions + act - 1;
        int cleanup = 0;
        for (;;) {
            const u8 *rec = a;
            i64 ti = sleb(&a);
            if (ti > 0) {
                const void *ct = ttype_at(ttype, tenc, (u64)ti);
                void *adj = native ? cxa_thrown(ue) : (void *)(ue + 1);
                /* no type: catch (...), which also takes what C++ did not throw */
                if (!ct || (native && adj && CXA(ue, CXA_TYPE, void *) && can_catch(ct, CXA(ue, CXA_TYPE, void *), &adj))) {
                    h->sel = ti;
                    h->adjusted = adj;
                    h->action = rec;
                    return 2;
                }
            } else if (ti < 0) {
                /* an exception specification: a list of type indexes; the handler (std::unexpected) runs
                 * unless one of them catches */
                int ok = 0;
                if (native && ttype) {
                    const u8 *s = ttype - ti - 1;
                    for (;;) {
                        u64 k = uleb(&s);
                        if (!k) break;
                        const void *ct = ttype_at(ttype, tenc, k);
                        void *tmp = cxa_thrown(ue);
                        if (ct && can_catch(ct, CXA(ue, CXA_TYPE, void *), &tmp)) { ok = 1; break; }
                    }
                }
                if (!ok) {
                    h->sel = ti;
                    h->adjusted = native ? cxa_thrown(ue) : (void *)(ue + 1);
                    h->action = rec;
                    return 2;
                }
            } else cleanup = 1;
            const u8 *t = a;
            i64 next = sleb(&t);
            if (!next) return cleanup;
            a += next;
        }
    }
    return 0;
}

/* ---------- lifted code's side ---------- */

static void areg_load(areg *r, const cpu_t *c) {
    memcpy(r->x, c->x, sizeof c->x);
    r->x[31] = c->sp;
    for (int i = 0; i < 8; i++) r->d[i] = c->v[8 + i].d[0];
    r->pc = c->x[30];
}

int aot_eh_unwind(cpu_t *c, u64 key) {
    u64 off = key & ~1ull, start, lsda;
    u32 enc;
    struct _Unwind_Exception *ue = (struct _Unwind_Exception *)(uintptr_t)CEXC(c);
    if (!eh_lookup(off, &start, &enc, &lsda)) eh_die("it reached a function with no unwind info", off);
    if (!(key & 1) && lsda) {
        eh_hit h;
        int k = eh_scan(lsda, start, off, ue, &h);
        if (k) {
            if (k == 2 && cxa_native(ue->exception_class)) {
                /* what __cxa_begin_catch returns and __cxa_call_unexpected reads; the C++ personality leaves them here */
                CXA(ue, CXA_ADJUSTED, void *) = h.adjusted;
                CXA(ue, CXA_SWITCH, i32) = (i32)h.sel;
                CXA(ue, CXA_ACTION, const u8 *) = h.action;
                CXA(ue, CXA_LSDA, const u8 *) = h.lsda;
                CXA(ue, CXA_TEMP, void *) = (void *)(uintptr_t)IMG(h.pad);
            }
            TRACE("m27aot-eh[%s]: %s at arm+0x%llx, landing pad +0x%llx selector %lld\n", aot_name, k == 2 ? "handler" : "cleanup",
                  (unsigned long long)off, (unsigned long long)h.pad, (long long)h.sel);
            c->x[0] = (u64)(uintptr_t)ue;
            c->x[1] = (u64)h.sel;
            CEXC(c) = 0;
            return 1;
        }
    }
    areg r;
    areg_load(&r, c);
    if (!eh_step(&r, off, enc)) eh_die("it reached a frame whose unwind rule is not handled", off);
    TRACE("m27aot-eh[%s]: through arm+0x%llx, sp 0x%llx -> 0x%llx\n", aot_name, (unsigned long long)off, (unsigned long long)c->sp,
          (unsigned long long)r.x[31]);
    memcpy(&c->x[19], &r.x[19], 12 * 8);
    c->sp = r.x[31];
    for (int i = 0; i < 8; i++) c->v[8 + i].d[0] = r.d[i];
    return 0;
}

/* ---------- the unwinder's side ---------- */

/* Search phase for the lifted frames under one aot_xcall: does one of them have a handler for ue? The walk
 * starts with the arm registers as they were at that call: the live ones if it is the innermost call, else
 * the ones saved by the entry (x86 -> arm) that was made under it. It ends at the lr of 0 every entry sets. */
static int eh_search(cpu_t *c, const xframe *f, struct _Unwind_Exception *ue) {
    areg r;
    areg_load(&r, c);
    if (f->erec) {
        for (const erec *e = c->erec; e; e = e->prev) {
            if (e->prev != f->erec) continue;
            memcpy(&r.x[19], e->x, 12 * 8);
            memcpy(r.d, e->d, 8 * 8);
            r.x[31] = e->sp;
            r.pc = r.x[30];
            break;
        }
    }
    for (int n = 0; r.pc && n < (1 << 20); n++) {
        u64 off = r.pc - 4 - IMG(0), start, lsda, sp = r.x[31];
        u32 enc;
        eh_hit h;
        if (!eh_lookup(off, &start, &enc, &lsda)) break;
        if (lsda && eh_scan(lsda, start, off, ue, &h) == 2) {
            TRACE("m27aot-eh[%s]: search: handler in the frame of arm+0x%llx\n", aot_name, (unsigned long long)off);
            return 1;
        }
        if (!eh_step(&r, off, enc) || r.x[31] < sp || r.x[31] > c->stack_hi) break;
    }
    return 0;
}

/* The x86 frames above this lifted code, searched before the unwinder gets to them, for one record it cannot
 * survive. libdispatch's client callouts (_dispatch_client_callout and its variants, under every block and
 * function libdispatch runs) carry ___dispatch_noexcept_personality, which answers _URC_FATAL_PHASE1_ERROR: an
 * exception nothing below caught ends the process there. In 27.3's x86 shared cache the reference to it in their
 * CIE was never linked (the field still holds its addend, 4), so the unwinder calls the CIE's own bytes as the
 * personality and the process dies of SIGSEGV in _Unwind_RaiseException, without the uncaught-exception report.
 * Nothing met this before lifted frames could be stepped over: the search used to stop at the first of them.
 * So: do the unwinder's search from here up on a copy of its cursor, and give the callout's answer for a frame
 * whose personality is not code in any image. Returns 1 for that, 0 to let the unwinder go on. */
typedef struct { u64 start_ip, end_ip, lsda, handler, gp, flags; u32 format, unwind_info_size; u64 unwind_info, extra; } eh_proc;
extern int unw_step(void *cursor);
extern int unw_get_proc_info(void *cursor, eh_proc *);
enum { EH_CURSOR_WORDS = 33 }; /* _LIBUNWIND_CURSOR_SIZE on x86_64: a cursor has no pointer into itself */
static int eh_dead_end_above(u64 cls, struct _Unwind_Exception *ue, struct _Unwind_Context *ctx) {
    u64 cur[EH_CURSOR_WORDS + 8];
    memcpy(cur, ctx, EH_CURSOR_WORDS * 8);
    for (int n = 0; n < 4096; n++) {
        eh_proc pi;
        Dl_info di;
        if (unw_step(cur) <= 0 || unw_get_proc_info(cur, &pi) != 0) return 0;
        if (!pi.handler) continue;
        if (!dladdr((void *)(uintptr_t)pi.handler, &di)) {
            TRACE("m27aot-eh[%s]: search: the frame of x86 %p has no usable personality (%p): the search ends there\n", aot_name,
                  (void *)(uintptr_t)pi.start_ip, (void *)(uintptr_t)pi.handler);
            return 1;
        }
        int r = ((int (*)(int, int, u64, struct _Unwind_Exception *, struct _Unwind_Context *))(uintptr_t)pi.handler)(
            1, UA_SEARCH, cls, ue, (struct _Unwind_Context *)cur);
        if (r == URC_HANDLER_FOUND) return 0;
        if (r != URC_CONTINUE_UNWIND) return 1;
    }
    return 0;
}

static int eh_personality(int version, int actions, u64 cls, struct _Unwind_Exception *ue, struct _Unwind_Context *ctx) {
    (void)version;
    /* a forced unwind (thread exit) is not for handlers; it leaves through aot_enter's caller as before */
    if (actions & UA_FORCE) return URC_CONTINUE_UNWIND;
    if (actions & UA_SEARCH) {
        const xframe *f = *(xframe **)(uintptr_t)(_Unwind_GetGR(ctx, 6) - 48);
        if (eh_search(aot_cpu(), f, ue)) return URC_HANDLER_FOUND;
        return eh_dead_end_above(cls, ue, ctx) ? URC_FATAL_PHASE1 : URC_CONTINUE_UNWIND;
    }
    /* The cleanup phase always comes back through the lifted frames, handler or not: they may have cleanups,
     * and the entry they return to puts the thread's arm state back before the unwind goes on. */
    TRACE("m27aot-eh[%s]: exception %p enters lifted code%s\n", aot_name, (void *)ue, actions & UA_HANDLER_FRAME ? " (handler here)" : "");
    _Unwind_SetGR(ctx, 0, (u64)(uintptr_t)ue);
    _Unwind_SetIP(ctx, (u64)(uintptr_t)aot_xcall_land);
    return URC_INSTALL_CONTEXT;
}

/* Hand-built .eh_frame records, registered one by one. They are built here, with absolute addresses, because
 * m27aot's linker does not carry an __eh_frame section, and that is as well: an image-wide table would make the
 * unwinder take the lifted functions for frames it can describe. Only the state at a call matters (nothing
 * unwinds from a prologue), so each function has one row. */
typedef struct { u8 b[128]; int n; } eh_buf;
static void put8(eh_buf *e, u8 v) { e->b[e->n++] = v; }
static void put32(eh_buf *e, u32 v) { memcpy(e->b + e->n, &v, 4); e->n += 4; }
static void put64(eh_buf *e, u64 v) { memcpy(e->b + e->n, &v, 8); e->n += 8; }
static void put_off(eh_buf *e, int reg, int slots) { put8(e, 0x80 | reg); put8(e, (u8)slots); } /* DW_CFA_offset: at CFA - 8 * slots */
static void close_rec(eh_buf *e, int at) {
    while ((e->n - at) % 8) put8(e, 0); /* DW_CFA_nop */
    u32 len = (u32)(e->n - at - 4);
    memcpy(e->b + at, &len, 4);
}
/* CIE (with a personality if pers) whose initial instructions are prog, then one FDE for [lo, hi). */
static void eh_register(const u8 *prog, int nprog, void *pers, char *lo, char *hi) {
    eh_buf *e = calloc(1, sizeof *e); /* stays registered for the life of the process */
    if (!e) abort();
    put32(e, 0);
    put32(e, 0); /* CIE */
    put8(e, 1);
    for (const char *s = pers ? "zPR" : "zR"; ; s++) { put8(e, (u8)*s); if (!*s) break; }
    put8(e, 1);    /* code alignment */
    put8(e, 0x78); /* data alignment -8 */
    put8(e, 16);   /* return address column: rip */
    put8(e, pers ? 10 : 1);
    if (pers) { put8(e, 0); put64(e, (u64)(uintptr_t)pers); }
    put8(e, 0); /* FDE pointers are absolute */
    memcpy(e->b + e->n, prog, nprog);
    e->n += nprog;
    close_rec(e, 0);
    int fde = e->n;
    put32(e, 0);
    put32(e, (u32)(fde + 4)); /* back to the CIE */
    put64(e, (u64)(uintptr_t)lo);
    put64(e, (u64)(hi - lo));
    put8(e, 0); /* no augmentation data */
    close_rec(e, fde);
    put32(e, 0);
    __register_frame(e->b + fde);
}

/* For rt/aot_cxx.cpp: ordinary rbp frames over [lo, hi) (CFA rbp + 16, rbp at CFA-16), saved: more DW_CFA_offset
 * rules, pers: a personality or NULL. */
void aot_eh_rbp_frames(const u8 *saved, int nsaved, void *pers, char *lo, char *hi) {
    eh_buf n = {{0}, 0};
    put8(&n, 0x0c); put8(&n, 6); put8(&n, 16);
    put_off(&n, 16, 1);
    put_off(&n, 6, 2);
    for (int k = 0; k < nsaved && k < 16; k++) put8(&n, saved[k]);
    eh_register(n.b, n.n, pers, lo, hi);
}

void aot_eh_init(void) {
    eh_trace = getenv("M27AOT_EH_TRACE") != NULL;
    /* aot_xcall, at its call: the frame is at [rbp-48], its erec holds the rbp of the aot_enter above
     * (efp), and that function's caller is the next frame the unwinder can describe:
     *   CFA = efp + 16, return address at CFA-8, rbp at CFA-16,
     *   rbx, r15 and r12..r14 where aot_enter saved them (eframe, which ends at efp):
     *   efp-32, efp-24, efp-344, efp-336, efp-328. */
    eh_buf x = {{0}, 0};
    put8(&x, 0x0f); /* DW_CFA_def_cfa_expression */
    put8(&x, 11);
    put8(&x, 0x76); put8(&x, 0x50);                     /* DW_OP_breg6 -48 */
    put8(&x, 0x06);                                     /* DW_OP_deref: the xframe */
    put8(&x, 0x23); put8(&x, offsetof(xframe, erec));   /* DW_OP_plus_uconst */
    put8(&x, 0x06);                                     /* the erec */
    put8(&x, 0x23); put8(&x, offsetof(erec, efp));
    put8(&x, 0x06);                                     /* efp */
    put8(&x, 0x23); put8(&x, 16);
    put_off(&x, 16, 1);
    put_off(&x, 6, 2);
    put_off(&x, 3, 6);
    put_off(&x, 15, 5);
    put_off(&x, 12, 45);
    put_off(&x, 13, 44);
    put_off(&x, 14, 43);
    eh_register(x.b, x.n, (void *)eh_personality, aot_xcall_start, aot_xcall_end);
    /* aot_enter and aot_enter_typed, at their calls: an ordinary rbp frame that changed no other register */
    eh_buf n = {{0}, 0};
    put8(&n, 0x0c); put8(&n, 6); put8(&n, 16); /* DW_CFA_def_cfa rbp + 16 */
    put_off(&n, 16, 1);
    put_off(&n, 6, 2);
    eh_register(n.b, n.n, NULL, aot_enter_start, aot_enter_end);
    eh_register(n.b, n.n, NULL, aot_enter_typed_start, aot_enter_typed_end);
}

_Static_assert(offsetof(xframe, erec) == 104 && offsetof(xframe, exc) == 296, "aot_x86.s and the CFA expression");
_Static_assert(offsetof(erec, efp) == 8, "the CFA expression");
_Static_assert(offsetof(eframe, rbx) == 368 && offsetof(eframe, r15) == 376 && offsetof(eframe, exc) == 384 && sizeof(eframe) == 400, "aot_x86.s");
_Static_assert(offsetof(eframe, r12) == 56 && offsetof(eframe, r14) == 72, "the saved registers of aot_xcall's unwind rule");
