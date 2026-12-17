/* Signature-driven argument marshalling between Apple AAPCS64 (the lifted code) and
 * x86_64 SysV (the libraries), in both directions. Signatures are Objective-C type
 * encodings: from the runtime for messages, from tables for C functions, from the
 * binary's own method lists for its methods. */
#include "aot.h"
void aot_err(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
#include <dlfcn.h>
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { K_VOID, K_INT, K_FLOAT, K_DOUBLE, K_STRUCT };

#define MAXLEAF 32
typedef struct leaf {
    u16 off;
    u8 kind; /* K_INT, K_FLOAT, K_DOUBLE */
    u8 size;
} leaf;

typedef struct aty {
    u8 kind;
    u8 sgn;   /* signed int */
    u16 size, align;
    u8 nleaf;
    u8 bad;   /* bit 0: could not be classified (opaque struct, union with floats...); bit 1: more than MAXLEAF
               * members, which only matters while the type is small enough to travel in registers */
    leaf l[MAXLEAF];
} aty;

#define MAXARG 24
typedef struct asig {
    aty ret;
    int nargs;
    aty args[MAXARG];
    int variadic;
    int swift_indirect; /* Swift indirect result: arm x8 -> x86 rax (encoding prefix '>') */
} asig;

/* ---------- encoding parser ---------- */

static const char *skip_quals(const char *p) {
    while (*p && strchr("rnNoORVA+j|!", *p))
        p++;
    return p;
}
static const char *skip_digits(const char *p) {
    if (*p == '-')
        p++;
    while (*p >= '0' && *p <= '9')
        p++;
    return p;
}

static void add_leaf(aty *t, u16 off, u8 kind, u8 size) {
    if (t->nleaf >= MAXLEAF) {
        t->bad |= 2;
        return;
    }
    t->l[t->nleaf++] = (leaf){off, kind, size};
}

static const char *parse_type(const char *p, aty *t);

static int ty_unusable(const aty *t) { return (t->bad & 1) || ((t->bad & 2) && t->size <= 16); }

/* parse one type and append its leaves to `into` at offset `base`. */
static const char *parse_into(const char *p, aty *into, u16 *off) {
    aty t;
    p = parse_type(p, &t);
    if (t.kind == K_VOID) {
        into->bad = 1;
        return p;
    }
    u16 a = t.align ? t.align : 1;
    *off = (u16)((*off + a - 1) & ~(a - 1));
    into->bad |= t.bad;
    if (t.kind == K_STRUCT)
        for (int i = 0; i < t.nleaf; i++)
            add_leaf(into, *off + t.l[i].off, t.l[i].kind, t.l[i].size);
    else /* a scalar member is one leaf */
        add_leaf(into, *off, t.kind, (u8)t.size);
    if (t.align > into->align)
        into->align = t.align;
    *off += t.size;
    return p;
}

static const char *parse_type(const char *p, aty *t) {
    memset(t, 0, sizeof *t);
    p = skip_quals(p);
    char ch = *p++;
    switch (ch) {
    case 'c': t->kind = K_INT; t->size = t->align = 1; t->sgn = 1; break;
    case 'C': case 'B': t->kind = K_INT; t->size = t->align = 1; break;
    case 's': t->kind = K_INT; t->size = t->align = 2; t->sgn = 1; break;
    case 'S': t->kind = K_INT; t->size = t->align = 2; break;
    case 'i': case 'l': t->kind = K_INT; t->size = t->align = 4; t->sgn = 1; break;
    case 'I': case 'L': t->kind = K_INT; t->size = t->align = 4; break;
    case 'q': t->kind = K_INT; t->size = t->align = 8; t->sgn = 1; break;
    case 'Q': t->kind = K_INT; t->size = t->align = 8; break;
    case 'f': t->kind = K_FLOAT; t->size = t->align = 4; break;
    case 'd': case 'D': t->kind = K_DOUBLE; t->size = t->align = 8; break;
    case 'v': t->kind = K_VOID; break;
    case '*': case '#': case ':': case '?':
        t->kind = K_INT; t->size = t->align = 8; break;
    case '@':
        t->kind = K_INT; t->size = t->align = 8;
        if (*p == '?') { p++; if (*p == '<') { int d = 0; do { if (*p == '<') d++; else if (*p == '>') d--; p++; } while (*p && d); } }
        else if (*p == '"') { p++; while (*p && *p != '"') p++; if (*p) p++; }
        break;
    case '^': {
        aty dummy;
        if (*p == '?') p++;
        else p = parse_type(p, &dummy);
        t->kind = K_INT; t->size = t->align = 8;
        break;
    }
    case 'b': /* bitfield in a struct: approximate as int of ceil(n/8) bytes */
        { int n = atoi(p); p = skip_digits(p); t->kind = K_INT; t->size = (u16)((n + 7) / 8); t->align = 1; }
        break;
    case '[': {
        int n = atoi(p);
        p = skip_digits(p);
        aty el;
        p = parse_type(p, &el);
        if (*p == ']') p++;
        t->kind = K_STRUCT;
        t->align = el.align ? el.align : 1;
        t->bad |= el.bad;
        if (el.kind == K_VOID) t->bad |= 1;
        for (int i = 0; i < n; i++) {
            if (el.kind == K_STRUCT)
                for (int k = 0; k < el.nleaf; k++)
                    add_leaf(t, (u16)(i * el.size + el.l[k].off), el.l[k].kind, el.l[k].size);
            else if (el.kind != K_VOID)
                add_leaf(t, (u16)(i * el.size), el.kind, (u8)el.size);
        }
        t->size = (u16)(n * el.size);
        break;
    }
    case '{': case '(': {
        char close = ch == '{' ? '}' : ')';
        int is_union = ch == '(';
        while (*p && *p != '=' && *p != close) p++; /* name */
        t->kind = K_STRUCT;
        t->align = 1;
        if (*p == close) { p++; t->bad = 1; break; } /* opaque */
        p++;
        u16 off = 0, maxsz = 0;
        while (*p && *p != close) {
            if (*p == '"') { p++; while (*p && *p != '"') p++; if (*p) p++; continue; }
            u16 o = is_union ? 0 : off;
            aty sub;
            const char *q = parse_type(p, &sub);
            if (is_union) {
                /* a union is fine only as raw integer bytes */
                if (sub.size > maxsz) maxsz = sub.size;
                if (sub.align > t->align) t->align = sub.align;
                for (int k = 0; k < sub.nleaf; k++) if (sub.l[k].kind != K_INT) t->bad = 1;
                p = q;
                continue;
            }
            p = parse_into(p, t, &o);
            off = o;
        }
        if (*p == close) p++;
        if (is_union) {
            t->nleaf = 0;
            for (u16 o = 0; o < maxsz; o += 8)
                add_leaf(t, o, K_INT, (u8)(maxsz - o >= 8 ? 8 : maxsz - o));
            off = maxsz;
        }
        u16 a = t->align;
        t->size = (u16)((off + a - 1) & ~(a - 1));
        break;
    }
    default:
        t->kind = K_INT; t->size = t->align = 8; t->bad = 1;
        break;
    }
    return p;
}

/* Method encoding: ret, then args, each followed by an offset. */
static int parse_sig(const char *enc, asig *s) {
    memset(s, 0, sizeof *s);
    const char *p = parse_type(enc, &s->ret);
    p = skip_digits(p);
    while (*p) {
        if (s->nargs >= MAXARG) return -1;
        aty *a = &s->args[s->nargs];
        p = parse_type(p, a);
        p = skip_digits(p);
        if (a->kind == K_VOID) return -1;
        s->nargs++;
    }
    /* a struct over 16 bytes goes in memory on both sides, whatever its members are (SIUserCtxCreate's 1104-byte
     * argument has 138): only its size and alignment are used, so too many members is no fault there */
    if (ty_unusable(&s->ret)) return -1;
    for (int i = 0; i < s->nargs; i++) if (ty_unusable(&s->args[i])) return -1;
    return 0;
}

/* ---------- classification ---------- */

/* arm64 homogeneous float aggregate: returns member count (1..4) or 0 */
static int hfa(const aty *t, u8 *fk) {
    if (t->kind != K_STRUCT || t->nleaf == 0 || t->nleaf > 4) return 0;
    u8 k = t->l[0].kind;
    if (k != K_FLOAT && k != K_DOUBLE) return 0;
    for (int i = 0; i < t->nleaf; i++)
        if (t->l[i].kind != k) return 0;
    if (t->size != t->nleaf * (k == K_FLOAT ? 4 : 8)) return 0;
    *fk = k;
    return t->nleaf;
}

/* x86 classes per eightbyte: 0 = INTEGER, 1 = SSE. Returns number of eightbytes, or 0
 * for MEMORY. */
static int x86_classes(const aty *t, u8 cls[2]) {
    if (t->kind == K_INT) { cls[0] = 0; return 1; }
    if (t->kind == K_FLOAT || t->kind == K_DOUBLE) { cls[0] = 1; return 1; }
    if (t->kind != K_STRUCT || t->size > 16 || t->size == 0) return 0;
    int n = (t->size + 7) / 8;
    cls[0] = cls[1] = 1;
    for (int i = 0; i < t->nleaf; i++) {
        if (t->l[i].off % t->l[i].size) return 0; /* unaligned field */
        if (t->l[i].kind == K_INT) cls[t->l[i].off / 8] = 0;
    }
    return n;
}

static int is_simple(const aty *t) { return t->kind != K_STRUCT; }

/* An argument narrower than 8 bytes past the eighth register: Apple arm64 packs it on the stack at its
 * natural alignment, where the generic bridges copy whole 8-byte words. */
static int packed_stack(const asig *s) {
    int gp = 0, fp = 0;
    for (int i = 0; i < s->nargs; i++) {
        const aty *t = &s->args[i];
        if (t->kind == K_FLOAT || t->kind == K_DOUBLE) {
            if (++fp > 8 && t->size < 8) return 1;
        } else if (++gp > 8 && t->size < 8) {
            return 1;
        }
    }
    return 0;
}

/* ---------- arm side ---------- */

typedef struct armcur {
    int ngrn, nsrn;
    u64 nsaa;
} armcur;

/* Read one argument of type t from arm state into buf (t->size bytes). */
static void arm_read(cpu_t *c, armcur *a, const aty *t, u8 *buf) {
    u8 fk;
    int k;
    if (t->kind == K_INT) {
        if (a->ngrn < 8) { memcpy(buf, &c->x[a->ngrn++], t->size); return; }
        u64 al = t->size; a->nsaa = (a->nsaa + al - 1) & ~(al - 1);
        memcpy(buf, (void *)a->nsaa, t->size); a->nsaa += t->size; return;
    }
    if (t->kind == K_FLOAT || t->kind == K_DOUBLE) {
        if (a->nsrn < 8) { memcpy(buf, &c->v[a->nsrn++], t->size); return; }
        u64 al = t->size; a->nsaa = (a->nsaa + al - 1) & ~(al - 1);
        memcpy(buf, (void *)a->nsaa, t->size); a->nsaa += t->size; return;
    }
    if ((k = hfa(t, &fk))) {
        int es = fk == K_FLOAT ? 4 : 8;
        if (a->nsrn + k <= 8) {
            for (int i = 0; i < k; i++) memcpy(buf + i * es, &c->v[a->nsrn + i], es);
            a->nsrn += k;
            return;
        }
        a->nsrn = 8;
        u64 al = t->align; a->nsaa = (a->nsaa + al - 1) & ~(al - 1);
        memcpy(buf, (void *)a->nsaa, t->size); a->nsaa += t->size; return;
    }
    if (t->size <= 16) {
        int w = (t->size + 7) / 8;
        if (a->ngrn + w <= 8) {
            u64 tmp[2] = {c->x[a->ngrn], w > 1 ? c->x[a->ngrn + 1] : 0};
            memcpy(buf, tmp, t->size);
            a->ngrn += w;
            return;
        }
        a->ngrn = 8;
        a->nsaa = (a->nsaa + 7) & ~7ull;
        memcpy(buf, (void *)a->nsaa, t->size); a->nsaa += (t->size + 7) & ~7u; return;
    }
    /* passed by reference */
    u64 ptr;
    if (a->ngrn < 8) ptr = c->x[a->ngrn++];
    else { a->nsaa = (a->nsaa + 7) & ~7ull; ptr = *(u64 *)a->nsaa; a->nsaa += 8; }
    memcpy(buf, (void *)ptr, t->size);
}

/* Write one argument into arm state; big structs are copied to *scratch (arm stack). */
static void arm_write(cpu_t *c, armcur *a, const aty *t, const u8 *buf, u64 *scratch) {
    u8 fk;
    int k;
    if (t->kind == K_INT) {
        u64 v = 0;
        memcpy(&v, buf, t->size);
        if (t->size < 4 && t->sgn) v = (u64)(u32)(i32)(t->size == 1 ? (i8)v : (i16)v);
        if (a->ngrn < 8) { c->x[a->ngrn++] = v; return; }
        u64 al = t->size; a->nsaa = (a->nsaa + al - 1) & ~(al - 1);
        memcpy((void *)a->nsaa, buf, t->size); a->nsaa += t->size; return;
    }
    if (t->kind == K_FLOAT || t->kind == K_DOUBLE) {
        if (a->nsrn < 8) { c->v[a->nsrn].q = 0; memcpy(&c->v[a->nsrn++], buf, t->size); return; }
        u64 al = t->size; a->nsaa = (a->nsaa + al - 1) & ~(al - 1);
        memcpy((void *)a->nsaa, buf, t->size); a->nsaa += t->size; return;
    }
    if ((k = hfa(t, &fk))) {
        int es = fk == K_FLOAT ? 4 : 8;
        if (a->nsrn + k <= 8) {
            for (int i = 0; i < k; i++) { c->v[a->nsrn + i].q = 0; memcpy(&c->v[a->nsrn + i], buf + i * es, es); }
            a->nsrn += k;
            return;
        }
        a->nsrn = 8;
        u64 al = t->align; a->nsaa = (a->nsaa + al - 1) & ~(al - 1);
        memcpy((void *)a->nsaa, buf, t->size); a->nsaa += t->size; return;
    }
    if (t->size <= 16) {
        int w = (t->size + 7) / 8;
        if (a->ngrn + w <= 8) {
            u64 tmp[2] = {0, 0};
            memcpy(tmp, buf, t->size);
            c->x[a->ngrn] = tmp[0];
            if (w > 1) c->x[a->ngrn + 1] = tmp[1];
            a->ngrn += w;
            return;
        }
        a->ngrn = 8;
        a->nsaa = (a->nsaa + 7) & ~7ull;
        memcpy((void *)a->nsaa, buf, t->size); a->nsaa += (t->size + 7) & ~7u; return;
    }
    *scratch = (*scratch - t->size) & ~15ull;
    memcpy((void *)*scratch, buf, t->size);
    if (a->ngrn < 8) c->x[a->ngrn++] = *scratch;
    else { a->nsaa = (a->nsaa + 7) & ~7ull; *(u64 *)a->nsaa = *scratch; a->nsaa += 8; }
}

/* arm return value from buf into x0/x1/v0..v3, or into [x8] when indirect. */
static void arm_set_ret(cpu_t *c, const aty *t, const u8 *buf, u64 x8) {
    u8 fk;
    int k;
    if (t->kind == K_VOID) return;
    if (t->kind == K_INT) {
        u64 v = 0;
        memcpy(&v, buf, t->size);
        if (t->size == 1) v = t->sgn ? (u64)(u32)(i32)(i8)v : (u64)(u8)v;
        else if (t->size == 2) v = t->sgn ? (u64)(u32)(i32)(i16)v : (u64)(u16)v;
        c->x[0] = v;
        return;
    }
    if (t->kind == K_FLOAT || t->kind == K_DOUBLE) { c->v[0].q = 0; memcpy(&c->v[0], buf, t->size); return; }
    if ((k = hfa(t, &fk))) {
        int es = fk == K_FLOAT ? 4 : 8;
        for (int i = 0; i < k; i++) { c->v[i].q = 0; memcpy(&c->v[i], buf + i * es, es); }
        return;
    }
    if (t->size <= 16) {
        u64 tmp[2] = {0, 0};
        memcpy(tmp, buf, t->size);
        c->x[0] = tmp[0];
        c->x[1] = tmp[1];
        return;
    }
    memcpy((void *)x8, buf, t->size);
}

static void arm_get_ret(cpu_t *c, const aty *t, u8 *buf, u64 x8) {
    u8 fk;
    int k;
    if (t->kind == K_VOID) return;
    if (t->kind == K_INT) { memcpy(buf, &c->x[0], t->size); return; }
    if (t->kind == K_FLOAT || t->kind == K_DOUBLE) { memcpy(buf, &c->v[0], t->size); return; }
    if ((k = hfa(t, &fk))) {
        int es = fk == K_FLOAT ? 4 : 8;
        for (int i = 0; i < k; i++) memcpy(buf + i * es, &c->v[i], es);
        return;
    }
    if (t->size <= 16) { u64 tmp[2] = {c->x[0], c->x[1]}; memcpy(buf, tmp, t->size); return; }
    memcpy(buf, (void *)x8, t->size);
}

/* ---------- x86 side ---------- */

typedef struct xcur {
    int gp, fp;
    u64 *stk;
    int nstk;
    int cap; /* words in stk when writing; 0 = not checked (the read side walks the caller's frame) */
} xcur;

static void x86_put(xframe *f, xcur *x, const aty *t, const u8 *buf) {
    u8 cls[2];
    int n = x86_classes(t, cls);
    if (n) {
        int ni = 0, ns = 0;
        for (int i = 0; i < n; i++) cls[i] ? ns++ : ni++;
        if (x->gp + ni <= 6 && x->fp + ns <= 8) {
            for (int i = 0; i < n; i++) {
                u64 w = 0;
                int len = t->size - i * 8 > 8 ? 8 : t->size - i * 8;
                memcpy(&w, buf + i * 8, len);
                if (t->kind == K_INT && t->size < 4 && t->sgn) w = (u64)(u32)(i32)(t->size == 1 ? (i8)w : (i16)w);
                if (cls[i]) { f->xmm[x->fp].q = 0; f->xmm[x->fp++].d[0] = w; }
                else f->gpr[x->gp++] = w;
            }
            return;
        }
    }
    /* stack, 8-byte slots (16-aligned types would need padding; rare) */
    int words = (t->size + 7) / 8;
    if (x->cap && x->nstk + words + 1 > x->cap) { aot_err("m27aot: typed call stack arguments overflow\n"); abort(); }
    if (t->align > 8 && (x->nstk & 1)) x->stk[x->nstk++] = 0;
    for (int i = 0; i < words; i++) {
        u64 w = 0;
        int len = t->size - i * 8 > 8 ? 8 : t->size - i * 8;
        memcpy(&w, buf + i * 8, len);
        x->stk[x->nstk++] = w;
    }
}

static void x86_get(const eframe *f, xcur *x, const aty *t, u8 *buf) {
    u8 cls[2];
    int n = x86_classes(t, cls);
    if (n) {
        int ni = 0, ns = 0;
        for (int i = 0; i < n; i++) cls[i] ? ns++ : ni++;
        if (x->gp + ni <= 6 && x->fp + ns <= 8) {
            for (int i = 0; i < n; i++) {
                u64 w = cls[i] ? f->xmm[x->fp++].d[0] : f->gpr[x->gp++];
                int len = t->size - i * 8 > 8 ? 8 : t->size - i * 8;
                memcpy(buf + i * 8, &w, len);
            }
            return;
        }
    }
    int words = (t->size + 7) / 8;
    if (t->align > 8 && (x->nstk & 1)) x->nstk++;
    memcpy(buf, &f->rsp[1 + x->nstk], t->size);
    x->nstk += words;
}

/* ---------- arm -> x86 typed call ---------- */

static int ret_in_memory(const aty *t) {
    u8 cls[2];
    return t->kind == K_STRUCT && x86_classes(t, cls) == 0;
}

/* Call x86 `target` with signature s, taking arguments from the arm state.
 * stret_target: used instead when the return is in memory (objc_msgSend_stret), or 0. */
static void call_typed(cpu_t *c, u64 target, u64 stret_target, const asig *s) {
    u8 arena[4096] __attribute__((aligned(16)));
    u8 *argp[MAXARG];
    size_t used = 0;
    armcur a = {0, 0, c->sp};
    u64 x8 = c->x[8];
    for (int i = 0; i < s->nargs; i++) {
        used = (used + 15) & ~15ul;
        argp[i] = arena + used;
        used += s->args[i].size;
        if (used > sizeof arena) { aot_err("m27aot: argument arena overflow\n"); abort(); }
        arm_read(c, &a, &s->args[i], argp[i]);
    }
    xframe f;
    memset(&f, 0, sizeof f);
    /* SIUserCtxCreate passes a 1104-byte struct by value: 147 stack words with its other arguments */
    u64 stk[512];
    xcur x = {0, 0, stk, 0, 512};
    u8 retbuf[512] __attribute__((aligned(16)));
    int mem = ret_in_memory(&s->ret);
    if (mem) {
        if (s->ret.size > sizeof retbuf) abort();
        f.gpr[x.gp++] = (u64)retbuf;
        if (stret_target) target = stret_target;
    }
    for (int i = 0; i < s->nargs; i++)
        x86_put(&f, &x, &s->args[i], argp[i]);
    f.nstack = (u64)x.nstk;
    f.stack = stk;
    f.target = target;
    f.rax = s->swift_indirect ? x8 : (u64)x.fp;
    f.r12 = c->x[21];
    f.r13 = c->x[20];
    f.r14 = c->x[22];
    f.erec = c->erec;
    aot_xcall(&f);
    if (__builtin_expect(f.exc != 0, 0)) {
        CEXC(c) = f.exc;
        return;
    }
    if (s->ret.kind == K_VOID) return;
    if (!mem) {
        u8 cls[2];
        int n = x86_classes(&s->ret, cls);
        u64 ints[2] = {f.orax, f.ordx};
        int ii = 0, ff = 0;
        for (int i = 0; i < n; i++) {
            u64 w = cls[i] ? f.oxmm[ff++].d[0] : ints[ii++];
            memcpy(retbuf + i * 8, &w, 8);
        }
    }
    arm_set_ret(c, &s->ret, retbuf, x8);
}

/* ---------- format strings ---------- */

/* xpc_create_with_format's language ("{key: %int64, other: %double}"): one argument per %name, two for
 * %data/length, a double only for %double. */
static int xpc_kinds(const char *f, char *kinds, int max) {
    int n = 0;
    for (const char *p = f; (p = strchr(p, '%')) && n < max - 1; p++) {
        kinds[n++] = strncmp(p + 1, "double", 6) ? 'i' : 'd';
        if (!strncmp(p + 1, "data/length", 11)) kinds[n++] = 'i';
    }
    return n;
}

/* Kinds of the variadic arguments of a printf/NSString format: 'i' or 'd'. Returns the
 * count, or -1. */
static int fmt_kinds(const char *f, char *kinds, int max, int coreutils) {
    int n = 0, maxpos = 0;
    char pos[64] = {0};
    for (const char *p = f; *p; p++) {
        if (*p != '%') continue;
        p++;
        if (*p == '%') continue;
        int position = 0;
        const char *q = p;
        int num = 0;
        while (*q >= '0' && *q <= '9') num = num * 10 + (*q++ - '0');
        if (*q == '$' && num) { position = num; p = q + 1; }
        while (*p && strchr("-+ #0'", *p)) p++;
        if (*p == '*') {
            p++;
            int wp = 0; const char *r = p; while (*r >= '0' && *r <= '9') wp = wp * 10 + (*r++ - '0');
            if (*r == '$' && wp) { if (wp < 64) pos[wp] = 'i'; if (wp > maxpos) maxpos = wp; p = r + 1; }
            else if (n < max) kinds[n++] = 'i';
        } else while (*p >= '0' && *p <= '9') p++;
        if (*p == '.') {
            p++;
            if (*p == '*') {
                p++;
                int wp = 0; const char *r = p; while (*r >= '0' && *r <= '9') wp = wp * 10 + (*r++ - '0');
                if (*r == '$' && wp) { if (wp < 64) pos[wp] = 'i'; if (wp > maxpos) maxpos = wp; p = r + 1; }
                else if (n < max) kinds[n++] = 'i';
            } else while (*p >= '0' && *p <= '9') p++;
        }
        while (*p && strchr("hlqLzjtv", *p)) p++;
        char k;
        switch (*p) {
        case 'a': case 'A': k = coreutils ? 'i' : 'd'; break; /* CoreUtils %a: a pointer to a network address */
        case 'f': case 'F': case 'e': case 'E': case 'g': case 'G': k = 'd'; break;
        case 0: return -1;
        default: k = 'i'; break;
        }
        if (position) { if (position < 64) pos[position] = k; if (position > maxpos) maxpos = position; }
        else if (n < max) kinds[n++] = k;
    }
    if (maxpos) {
        for (int i = 1; i <= maxpos && i <= max; i++) kinds[i - 1] = pos[i] ? pos[i] : 'i';
        return maxpos;
    }
    return n;
}

static void *rt_sym(const char *name) {
    void *p = dlsym(RTLD_DEFAULT, name);
    return p;
}

#define VA_MAX 256

/* Call a variadic x86 function: `fixed` integer arguments from x0.., then the n arm stack slots typed by kinds. */
static void call_va(cpu_t *c, u64 target, u32 fixed, const char *kinds, int n) {
    xframe f;
    memset(&f, 0, sizeof f);
    u64 stk[VA_MAX + 8];
    int ns = 0, gp = 0, fp = 0;
    for (u32 i = 0; i < fixed && i < 8; i++) {
        if (gp < 6) f.gpr[gp++] = c->x[i];
        else stk[ns++] = c->x[i];
    }
    u64 *va = (u64 *)c->sp;
    for (int i = 0; i < n; i++) {
        u64 w = va[i];
        if (kinds[i] == 'd') {
            if (fp < 8) { f.xmm[fp].q = 0; f.xmm[fp++].d[0] = w; }
            else stk[ns++] = w;
        } else {
            if (gp < 6) f.gpr[gp++] = w;
            else stk[ns++] = w;
        }
    }
    f.nstack = (u64)ns;
    f.stack = stk;
    f.target = target;
    f.rax = (u64)fp;
    f.erec = c->erec;
    aot_xcall(&f);
    if (__builtin_expect(f.exc != 0, 0)) {
        CEXC(c) = f.exc;
        return;
    }
    c->x[0] = f.orax;
    c->x[1] = f.ordx;
    c->v[0] = f.oxmm[0];
}

/* XPC dictionary fillers (IMInsert...ToXPCDictionary, APSInsert...): (dict, key, value, key, value, ..., NULL).
 * A value may be nil or 0, so only a key ends the list. dbl: the values are read as double. They return BOOL. */
void aot_call_pairs(cpu_t *c, u64 target, u32 fixed, u32 dbl) {
    char kinds[VA_MAX];
    int n = 0;
    const u64 *va = (const u64 *)c->sp;
    for (u64 key = c->x[fixed - 1]; key && n + 2 <= VA_MAX; key = va[n - 1]) {
        kinds[n++] = dbl ? 'd' : 'i';
        kinds[n++] = 'i';
    }
    call_va(c, target, fixed, kinds, n);
    c->x[0] = (u8)c->x[0];
}

/* The argument kinds a format string asks for, 0 if there is none. objc_fmt: 0 a C format, 1 an NSString/CFString,
 * 2 a CoreUtils C format, 3 an XPC one. kinds holds 64. */
static int fmt_args(const char *fs, u32 objc_fmt, char *kinds) {
    char tmp[4096];
    if (objc_fmt == 1 && fs) {
        /* Lazy init shared by all threads: publish the dependent pointer first, the flag last (release/acquire). */
        static const char *(*getptr)(const void *, u32);
        static int (*getcs)(const void *, char *, long, u32);
        static int cf_ready;
        if (!__atomic_load_n(&cf_ready, __ATOMIC_ACQUIRE)) {
            getptr = rt_sym("CFStringGetCStringPtr");
            getcs = rt_sym("CFStringGetCString");
            __atomic_store_n(&cf_ready, 1, __ATOMIC_RELEASE);
        }
        const char *p = getptr ? getptr(fs, 0x08000100) : NULL;
        if (!p && getcs && getcs(fs, tmp, sizeof tmp, 0x08000100)) p = tmp;
        fs = p;
    }
    int cu = objc_fmt == 2;
    int n = !fs ? -1 : objc_fmt == 3 ? xpc_kinds(fs, kinds, 56) : fmt_kinds(fs, kinds, 56, cu);
    if (n < 0) n = 0;
    /* CoreUtils extensions can take several arguments each (%H: pointer, length, limit). Extra trailing integer
     * words are harmless, missing ones are not. */
    for (int i = 0; cu && fs && i < 8; i++) kinds[n++] = 'i';
    return n;
}

/* fixed: number of leading integer arguments in x0.. (including self/_cmd for messages);
 * fmtreg: index of the format argument; objc_fmt: see fmt_args. */
void aot_call_fmt(cpu_t *c, u64 target, u32 fixed, u32 fmtreg, u32 objc_fmt) {
    char kinds[64];
    int n = fmt_args((const char *)c->x[fmtreg], objc_fmt, kinds);
    call_va(c, target, fixed, kinds, n);
}

/* ---------- Objective-C messages ---------- */

typedef struct objc_super_s { u64 receiver, cls; } objc_super_s;

typedef struct tentry {
    void (*fn)(cpu_t *, u32);
    u64 entry;
    const char *enc;
    asig *sig;
} tentry;

enum { P_GENERIC, P_TYPED, P_VAINT, P_VAFMT, P_VACFMT, P_RETEXT, P_TAKESVA, P_MAYFMT };
typedef struct plan {
    u64 cls, sel;
    int kind;
    int a, b;
    asig sig;
    struct plan *next;
} plan;

#define NBUCKET 4096
static plan *buckets[NBUCKET];
static pthread_mutex_t plan_lock = PTHREAD_MUTEX_INITIALIZER;

/* selector tables generated from the SDK (aot_variadic_sel). */
/* kind: 1 C-string format, 2 NSString format (older programs' tables leave it 0 = NSString) */
typedef struct { const char *sel; u8 fixed, fmt, kind; } varsel;
extern const varsel aot_variadic_sel[] __attribute__((weak, visibility("hidden")));
extern const u64 aot_nvariadic_sel __attribute__((weak, visibility("hidden")));

static const varsel *find_varsel(const char *name) {
    if (!&aot_nvariadic_sel) return NULL;
    u64 lo = 0, hi = aot_nvariadic_sel;
    while (lo < hi) {
        u64 mid = (lo + hi) / 2;
        int r = strcmp(aot_variadic_sel[mid].sel, name);
        if (r == 0) return &aot_variadic_sel[mid];
        if (r < 0) lo = mid + 1; else hi = mid;
    }
    return NULL;
}

/* A method no table knows whose selector ends in "format:" and whose last argument is an object or a C string may take
 * variadic arguments for it: @encode does not say (storeuid: -[SSLogManager logLevel:inFunction:inFile:atLine:
 * withFormat:]). Whether this call has any shows in the format itself, see P_MAYFMT. Only for integer and pointer
 * arguments that all travel in registers on arm64, which puts the variadic ones at the top of the arm stack. */
static void maybe_fmt(plan *p, const char *sel, const char *enc) {
    size_t n = strlen(sel);
    if (n < 7 || strcmp(sel + n - 6, "ormat:") || (sel[n - 7] != 'f' && sel[n - 7] != 'F')) return;
    const asig *s = &p->sig;
    if (s->nargs < 3 || s->nargs > 8) return;
    const char *q = skip_digits(parse_type(enc, &(aty){0})), *last = q;
    for (int i = 0; i < s->nargs; i++) {
        if (s->args[i].kind != K_INT) return;
        last = skip_quals(q);
        q = skip_digits(parse_type(q, &(aty){0}));
    }
    if (*last != '*' && (*last != '@' || last[1] == '?')) return;
    p->kind = P_MAYFMT;
    p->a = s->nargs;
    p->b = *last == '@';
}

static plan *make_plan(u64 cls, u64 sel) {
    static void *(*getClassMethodish)(u64, u64);
    static const char *(*typeenc)(void *);
    static const char *(*selname)(u64);
    if (!getClassMethodish) {
        getClassMethodish = rt_sym("class_getInstanceMethod");
        typeenc = rt_sym("method_getTypeEncoding");
        selname = rt_sym("sel_getName");
    }
    plan *p = calloc(1, sizeof *p);
    p->cls = cls;
    p->sel = sel;
    p->kind = P_GENERIC;
    const char *sn = selname ? selname(sel) : NULL;
    const varsel *vs = sn ? find_varsel(sn) : NULL;
    if (vs) {
        p->kind = !vs->fmt ? P_VAINT : vs->kind == 1 ? P_VACFMT : P_VAFMT;
        p->a = 2 + vs->fixed;
        p->b = vs->fmt ? 1 + vs->fmt : 0;
        return p;
    }
    void *m = (cls && getClassMethodish) ? getClassMethodish(cls, sel) : NULL;
    const char *enc = m ? typeenc(m) : NULL;
    if (enc && strstr(enc, "{__va_list_tag=")) {
        /* a va_list parameter (initWithFormat:arguments: and friends): the arm one is a pointer to the
           stack slots, the x86 one a pointer to a __va_list_tag. Find its register; every argument
           before it must be an integer or pointer. */
        const char *q = skip_digits(parse_type(enc, &(aty){0}));
        for (int i = 0; *q && i < 8; i++) {
            if (!strncmp(skip_quals(q), "[1{__va_list_tag=", 17)) { p->kind = P_TAKESVA; p->a = i; break; }
            aty t;
            q = skip_digits(parse_type(q, &t));
            if (t.kind != K_INT) break;
        }
        if (p->kind == P_TAKESVA) return p;
    }
    if (enc && parse_sig(enc, &p->sig) == 0) {
        int simple = is_simple(&p->sig.ret);
        for (int i = 0; i < p->sig.nargs; i++) simple &= is_simple(&p->sig.args[i]);
        if (!simple) p->kind = P_TYPED;
        else if (packed_stack(&p->sig)) {
            p->kind = P_TYPED;
            if (getenv("M27AOT_PLANLOG")) aot_err("m27aot: packed plan %s %s\n", sn ? sn : "?", enc);
        }
        else if (p->sig.ret.kind == K_INT && p->sig.ret.size < 4) p->kind = P_RETEXT;
        if (simple && sn && p->kind != P_TYPED) maybe_fmt(p, sn, enc);
    }
    return p;
}

static plan *get_plan(u64 cls, u64 sel) {
    u64 h = ((cls >> 4) ^ (sel >> 3) * 0x9E3779B97F4A7C15ull) >> 52;
    h &= NBUCKET - 1;
    for (plan *p = __atomic_load_n(&buckets[h], __ATOMIC_ACQUIRE); p; p = p->next)
        if (p->cls == cls && p->sel == sel) return p;
    pthread_mutex_lock(&plan_lock);
    for (plan *p = buckets[h]; p; p = p->next)
        if (p->cls == cls && p->sel == sel) { pthread_mutex_unlock(&plan_lock); return p; }
    plan *p = make_plan(cls, sel);
    p->next = buckets[h];
    __atomic_store_n(&buckets[h], p, __ATOMIC_RELEASE);
    pthread_mutex_unlock(&plan_lock);
    return p;
}

static void ret_ext(cpu_t *c, const aty *t) {
    if (t->size == 1) c->x[0] = t->sgn ? (u64)(u32)(i32)(i8)c->x[0] : (u64)(u8)c->x[0];
    else if (t->size == 2) c->x[0] = t->sgn ? (u64)(u32)(i32)(i16)c->x[0] : (u64)(u16)c->x[0];
}

/* objc_msgSend / objc_msgSendSuper2 from lifted code. */
void aot_msgsend(cpu_t *c, u64 target, u64 stret_target, int super2) {
    /* Lazy init shared by all threads: both pointers are written before the flag is released. */
    static u64 (*getclass)(u64);
    static u64 (*superclass)(u64);
    static int cls_ready;
    if (!__atomic_load_n(&cls_ready, __ATOMIC_ACQUIRE)) {
        getclass = rt_sym("object_getClass");
        superclass = rt_sym("class_getSuperclass");
        __atomic_store_n(&cls_ready, 1, __ATOMIC_RELEASE);
    }
    u64 self, cls;
    if (super2) {
        objc_super_s *s = (objc_super_s *)c->x[0];
        self = s ? s->receiver : 0;
        cls = s ? superclass(s->cls) : 0;
    } else {
        self = c->x[0];
        cls = self ? getclass(self) : 0;
    }
    if (!self) {
        c->x[0] = 0;
        c->x[1] = 0;
        for (int i = 0; i < 4; i++) c->v[i].q = 0;
        return;
    }
    /* The method is arm code of this image: call its lifted function with the arm state as it is, whatever
     * the plan. Marshalling by @encode and back through aot_enter cannot carry what only arm callees
     * read: a big struct argument passed by reference (CATransform3D in x2), a C++ class that comes
     * back through x8 however small it is, a va_list that is a pointer to the stack slots.
     * The same when the IMP is an imp_implementationWithBlock trampoline (libobjc x86 code) whose block's
     * invoke is such a function: libobjc's arm64 trampoline is `mov x1, x0; ldr x0, block`, so do that
     * (_cmd is dropped, x2.. and x8 stay) and call the invoke. Nothing is cached: imp_removeBlock and
     * class_replaceMethod can change what the selector means. */
    static u64 (*getimp)(u64, u64);
    static u64 (*getblock)(u64);
    static int imp_ready;
    if (!__atomic_load_n(&imp_ready, __ATOMIC_ACQUIRE)) {
        getimp = rt_sym("class_getMethodImplementation");
        getblock = rt_sym("imp_getBlock");
        __atomic_store_n(&imp_ready, 1, __ATOMIC_RELEASE);
    }
    void (*own_fn)(cpu_t *, u32) = NULL;
    u32 own_entry = 0;
    u64 blk = 0;
    /* The lookup can run +initialize or +resolveInstanceMethod:, arm code of this image that comes back
     * in through aot_enter on this cpu_t and leaves x0..x18 and v0..v7 as it likes: keep the arguments. */
    u64 sx[9];
    v128 sv[8];
    memcpy(sx, c->x, sizeof sx);
    memcpy(sv, c->v, sizeof sv);
    int own = 0;
    if (getimp) {
        u64 imp = getimp(cls, c->x[1]);
        own = aot_find_fn(imp, &own_fn, &own_entry);
        if (!own && imp && getblock) {
            u64 b = getblock(imp); /* NULL for an IMP that is not a block trampoline */
            if (b && aot_find_fn(*(u64 *)(b + 16) /* Block_layout.invoke */, &own_fn, &own_entry)) {
                own = 1;
                blk = b;
            }
        }
    }
    plan *p = own ? NULL : get_plan(cls, c->x[1]);
    memcpy(c->x, sx, sizeof sx);
    memcpy(c->v, sv, sizeof sv);
    static int trace = -1;
    if (trace < 0) trace = getenv("AOT_TRACE") != NULL;
    if (trace) {
        static const char *(*selname)(u64);
        static const char *(*clsname)(u64);
        if (!selname) { selname = rt_sym("sel_getName"); clsname = rt_sym("class_getName"); }
        dprintf(2, "[aot] %s[%s %s] kind=%d lr=+0x%llx\n", super2 ? "super " : "", clsname(cls), selname(c->x[1]), own ? (blk ? -2 : -1) : p->kind,
                (unsigned long long)(c->x[30] - IMG(0)));
    }
    if (own) {
        if (blk) {
            c->x[1] = self;
            c->x[0] = blk;
        } else if (super2) c->x[0] = self;
        own_fn(c, own_entry);
        return;
    }
    switch (p->kind) {
    case P_GENERIC:
        aot_call_generic(c, target);
        return;
    case P_RETEXT:
        aot_call_generic(c, target);
        ret_ext(c, &p->sig.ret);
        return;
    case P_TYPED:
        call_typed(c, target, stret_target, &p->sig);
        return;
    case P_VAINT: {
        extern void aot_call_vaint(cpu_t * c, u64 target, u32 nfixed);
        aot_call_vaint(c, target, (u32)p->a);
        return;
    }
    case P_MAYFMT: {
        /* the format may also be an NSNumberFormatter's, an AVAudioFormat or the like: only a string with conversions
         * in it makes this a variadic call, and then the extra arguments do no harm to a method that ignores them */
        static u64 (*iskind)(u64, u64);
        static u64 nsstring;
        if (!__atomic_load_n(&nsstring, __ATOMIC_ACQUIRE)) {
            u64 (*getcls)(const char *) = rt_sym("objc_getClass");
            __atomic_store_n(&iskind, rt_sym("objc_opt_isKindOfClass"), __ATOMIC_RELAXED);
            __atomic_store_n(&nsstring, getcls ? getcls("NSString") : 0, __ATOMIC_RELEASE);
        }
        u64 f = c->x[p->a - 1];
        char kinds[64];
        int n = f && (!p->b || (nsstring && (u8)iskind(f, nsstring))) ? fmt_args((const char *)f, (u32)p->b, kinds) : 0;
        if (n) call_va(c, target, (u32)p->a, kinds, n);
        else aot_call_generic(c, target);
        ret_ext(c, &p->sig.ret);
        return;
    }
    case P_VAFMT:
        aot_call_fmt(c, target, (u32)p->a, (u32)p->b, 1);
        return;
    case P_VACFMT:
        aot_call_fmt(c, target, (u32)p->a, (u32)p->b, 0);
        return;
    case P_TAKESVA: {
        struct { u32 gp, fp; void *ov, *rs; } va = { 48, 304, (void *)c->x[p->a], 0 };
        c->x[p->a] = (u64)&va;
        aot_call_generic(c, target);
        return;
    }
    }
}

/* Typed C call with a static encoding (from the generated tables). */
typedef struct csig_cache { const char *enc; asig *sig; } csig_cache;
void aot_call_csig(cpu_t *c, u64 target, csig_cache *cc) {
    asig *s = __atomic_load_n(&cc->sig, __ATOMIC_ACQUIRE);
    if (!s) {
        s = calloc(1, sizeof *s);
        const char *e = cc->enc + (cc->enc[0] == '>');
        if (parse_sig(e, s) != 0) {
            aot_err("m27aot: bad C signature %s\n", cc->enc);
            abort();
        }
        s->swift_indirect = cc->enc[0] == '>'; /* after parse_sig, which clears s */
        __atomic_store_n(&cc->sig, s, __ATOMIC_RELEASE);
    }
    call_typed(c, target, 0, s);
}

/* A variadic C call with a typed fixed part (sandbox_check_by_audit_token(audit_token_t, op, type, ...)): Apple
 * arm64 passes the variadic part on the stack, x86_64 in the next registers. Move the stack slots into the
 * registers after the nfixed fixed ones, then marshal by the signature, which lists them as 8-byte integers. */
void aot_call_csig_va(cpu_t *c, u64 target, csig_cache *cc, u32 nfixed) {
    u64 sp = c->sp;
    for (u32 i = nfixed; i < 8; i++)
        c->x[i] = M64(sp + 8 * (i - nfixed));
    aot_call_csig(c, target, cc);
}

/* ---------- x86 -> arm typed entry ---------- */

/* Like aot_enter_c, but marshals by signature. f->fn holds the tentry*. */
void aot_enter_typed_c(eframe *f) {
    tentry *te = (tentry *)(void *)f->fn;
    asig *s = __atomic_load_n(&te->sig, __ATOMIC_ACQUIRE);
    if (!s) {
        s = calloc(1, sizeof *s);
        if (parse_sig(te->enc, s) != 0) {
            aot_err("m27aot: bad entry signature %s\n", te->enc);
            abort();
        }
        __atomic_store_n(&te->sig, s, __ATOMIC_RELEASE);
    }
    cpu_t *c = aot_cpu();
    u64 save[12];
    for (int i = 0; i < 12; i++) save[i] = c->x[19 + i];
    u64 save_sp = c->sp;
    u64 save_v[8];
    for (int i = 0; i < 8; i++) save_v[i] = c->v[8 + i].d[0];

    u8 arena[4096] __attribute__((aligned(16)));
    u8 *argp[MAXARG];
    size_t used = 0;
    xcur x = {0, 0, NULL, 0};
    int mem = ret_in_memory(&s->ret);
    u64 sret = 0;
    if (mem) sret = f->gpr[x.gp++];
    for (int i = 0; i < s->nargs; i++) {
        used = (used + 15) & ~15ul;
        argp[i] = arena + used;
        used += s->args[i].size;
        if (used > sizeof arena) abort();
        x86_get(f, &x, &s->args[i], argp[i]);
    }
    u64 sp = (save_sp - 128) & ~15ull;
    u64 scratch = sp;
    /* big by-reference structs live below the outgoing stack area */
    sp -= 1024;
    u64 argtop = sp;
    sp -= 512; /* outgoing stack args */
    sp &= ~15ull;
    armcur a = {0, 0, sp};
    for (int i = 0; i < s->nargs; i++) arm_write(c, &a, &s->args[i], argp[i], &scratch);
    if (scratch < argtop) { aot_err("m27aot: typed entry scratch overflow\n"); abort(); }
    u8 retbuf[512] __attribute__((aligned(16)));
    c->x[8] = mem ? sret : (u64)retbuf;
    c->x[20] = f->r13;
    c->x[21] = f->r12;
    c->x[22] = f->r14;
    c->sp = sp;
    c->x[30] = 0;
    erec er = {c->erec, (u64)f->rsp - 8, save, save_v, save_sp};
    c->erec = &er;
    te->fn(c, (u32)te->entry);
    c->erec = er.prev;
    /* an exception that no lifted frame took goes on in the x86 caller: aot_enter_typed resumes it */
    f->exc = CEXC(c);
    CEXC(c) = 0;
    memset(f->oxmm, 0, sizeof f->oxmm);
    f->orax = c->x[0];
    f->ordx = c->x[1];
    f->or12 = c->x[21];
    f->or13 = c->x[20];
    f->or14 = c->x[22];
    if (f->exc) {
        /* nothing was returned */
    } else if (mem) {
        u8 fk;
        if (hfa(&s->ret, &fk)) arm_get_ret(c, &s->ret, (u8 *)sret, 0); /* HFA > 16 bytes: v0..v3 on arm, memory on x86 */
        f->orax = sret;
    } else if (s->ret.kind != K_VOID) {
        arm_get_ret(c, &s->ret, retbuf, (u64)retbuf);
        u8 cls[2];
        int n = x86_classes(&s->ret, cls);
        int ii = 0, ff = 0;
        u64 ints[2] = {0, 0};
        for (int i = 0; i < n; i++) {
            u64 w = 0;
            int len = s->ret.size - i * 8 > 8 ? 8 : s->ret.size - i * 8;
            memcpy(&w, retbuf + i * 8, len);
            if (cls[i]) f->oxmm[ff++].d[0] = w;
            else ints[ii++] = w;
        }
        f->orax = ints[0];
        f->ordx = ints[1];
    }
    for (int i = 0; i < 12; i++) c->x[19 + i] = save[i];
    for (int i = 0; i < 8; i++) c->v[8 + i].d[0] = save_v[i];
    c->sp = save_sp;
}

/* ---- std::string between the layouts (bridge.rs Kind::CxxStr) ----
 * Apple's arm64 libc++ has the alternate string layout, x86_64's the standard one:
 *   alternate: long {data, size, cap | 1 << 63}  short {chars[23], size (bit 7 clear) at byte 23}
 *   standard:  long {cap | 1, size, data}        short {size << 1 at byte 0, chars from byte 1}
 * (cap: the size of the allocation, which libc++ keeps even). Both keep at most 22 characters in place, so a string
 * converts either way without allocating: a long one hands over its buffer. Arm code builds its strings inline, so a
 * C++ library function that takes one gets the alternate layout unless the bridge converts it (CoreLocationAgent:
 * a long message name read as a short string of pointer bytes, a nil key, an uncaught exception; KNOWN-ISSUES C3). */
typedef struct { u64 w[3], arm; } aot_xstr;

static int aot_peek(u64 a, void *buf, u64 n) {
    mach_vm_size_t got = 0;
    return mach_vm_read_overwrite(mach_task_self(), a, n, (mach_vm_address_t)buf, &got) == KERN_SUCCESS && got == n;
}
/* What is at p, read without faulting (a register the bridge only guesses at may hold anything), copied to w:
 * 0 no alternate-layout string, 1 an empty one (zeroed memory looks like that too), 2 a string with characters and
 * a NUL right after them. */
static int aot_alt_kind(u64 p, u64 w[3]) {
    if (p < 0x1000 || (p & 7) || !aot_peek(p, w, 24)) return 0;
    if (w[2] >> 63) {
        u64 cap = w[2] & ~(1ull << 63);
        char z = 1;
        if (w[0] < 0x1000 || w[1] >= cap || cap >= (1ull << 47) || !aot_peek(w[0] + w[1], &z, 1) || z) return 0;
        return w[1] ? 2 : 1;
    }
    const unsigned char *b = (const unsigned char *)w;
    unsigned n = b[23];
    if (n > 22 || b[n]) return 0;
    for (unsigned i = 0; i < n; i++)
        if (!b[i]) return 0;
    return n ? 2 : 1;
}
static void aot_alt_to_std(const u64 *a, u64 *x) {
    if (a[2] >> 63) {
        x[0] = (a[2] & ~(1ull << 63)) | 1, x[1] = a[1], x[2] = a[0];
        return;
    }
    unsigned char *b = (unsigned char *)x;
    unsigned n = ((const unsigned char *)a)[23];
    memset(x, 0, 24);
    b[0] = (unsigned char)(n << 1);
    memcpy(b + 1, a, n);
}
static void aot_std_to_alt(const u64 *x, u64 *a) {
    if (x[0] & 1) {
        u64 d = x[2], n = x[1], cap = x[0] & ~1ull;
        a[0] = d, a[1] = n, a[2] = cap | (1ull << 63);
        return;
    }
    const unsigned char *b = (const unsigned char *)x;
    unsigned char t[24] = {0};
    unsigned n = b[0] >> 1;
    if (n > 22) n = 22;
    memcpy(t, b + 1, n);
    t[23] = (unsigned char)n;
    memcpy(a, t, 24);
}

/* Argument register reg holds the address of an arm string: point it at a standard-layout copy in s (a long one
 * shares the characters). Anything that does not look like a string is passed on as it is. */
void aot_xstr_in(cpu_t *c, u32 reg, aot_xstr *s) {
    u64 p = c->x[reg], a[3];
    s->arm = 0;
    if (!aot_alt_kind(p, a)) return;
    aot_alt_to_std(a, s->w);
    s->arm = p;
    c->x[reg] = (u64)s->w;
}

/* A function under a class that may be a static member: 1 when the string is one register lower than for a member
 * (where `this` would be), so the call is a static one. A tie (both look like strings, or neither) counts as a member. */
u32 aot_xstr_static(cpu_t *c, u32 reg) {
    u64 w[3];
    return reg > 0 && aot_alt_kind(c->x[reg - 1], w) > aot_alt_kind(c->x[reg], w);
}

/* After the call. back: the callee had a `std::string &` or the string by value, so it may have changed it, grown
 * it into a new buffer (freeing the old one) or moved the buffer out: the caller's string takes what the copy holds
 * now. A `const std::string &` was only read. */
void aot_xstr_out(aot_xstr *s, int back) {
    if (s->arm && back) aot_std_to_alt(s->w, (u64 *)s->arm);
}

/* A `const std::string &` the callee returned: an alternate-layout view of it, one per string address (the caller
 * may keep the reference a while), brought up to date on every return. A long string's view shares its characters. */
#define AOT_XRET 256
static struct { u64 key, a[3]; } aot_xret[AOT_XRET];
static unsigned aot_xret_next;
static volatile char aot_xret_lock;
u64 aot_xstr_ret(u64 s) {
    if (s < 0x1000 || (s & 7)) return s;
    while (__atomic_test_and_set(&aot_xret_lock, __ATOMIC_ACQUIRE)) {
    }
    unsigned k = 0;
    while (k < AOT_XRET && aot_xret[k].key != s) k++;
    if (k == AOT_XRET) {
        k = aot_xret_next++ % AOT_XRET;
        aot_xret[k].key = s;
    }
    aot_std_to_alt((const u64 *)s, aot_xret[k].a);
    u64 r = (u64)aot_xret[k].a;
    __atomic_clear(&aot_xret_lock, __ATOMIC_RELEASE);
    return r;
}
