/* Signature-driven argument marshalling between Apple AAPCS64 (the lifted code) and
 * x86_64 SysV (the libraries), in both directions. Signatures are Objective-C type
 * encodings: from the runtime for messages, from tables for C functions, from the
 * binary's own method lists for its methods. */
#include "aot.h"
void aot_err(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
#include <dlfcn.h>
#include <errno.h>
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { K_VOID, K_INT, K_FLOAT, K_DOUBLE, K_STRUCT, K_VEC /* a 16-byte vector; as a leaf 8 bytes too */ };

#define MAXLEAF 32
typedef struct leaf {
    u16 off;
    u8 kind; /* K_INT, K_FLOAT, K_DOUBLE, K_VEC */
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

/* A run of bitfields after `off`; returns the offset behind it. @encode has their widths, not their declared type, so this
 * takes the smallest integers that hold the run, on their own alignment: {?=fffs{?=b3b1b1b11}} (TemplateUI's lengths) is
 * 16 bytes, returned in x0 and x1. With a byte or more for each field it came to 20, a result in memory: the bridge wrote
 * it to whatever x8 still held (Books: over a string, which crashed later when it was released). */
static u16 add_bits(aty *t, u16 off, unsigned bits) {
    u16 n = (u16)((bits + 7) / 8), a = n <= 1 ? 1 : n <= 2 ? 2 : n <= 4 ? 4 : n <= 8 ? 8 : 4;
    n = (u16)((n + a - 1) & ~(a - 1));
    off = (u16)((off + a - 1) & ~(a - 1));
    if (a > t->align) t->align = a;
    for (u16 o = 0; o < n; o += a) add_leaf(t, (u16)(off + o), K_INT, (u8)a);
    return (u16)(off + n);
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
    /* not @encode's, which writes nothing at all for a vector: m27aot's own signatures (Z in the header tables, w in
     * bridge.rs; simd_float4x4 is {?=ZZZZ}: v0..v3 on arm64, memory on x86_64) and vec_fix */
    case 'Z': case 'w': t->kind = K_VEC; t->size = t->align = 16; break;
    case 'h': t->kind = K_VEC; t->size = t->align = 8; break;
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
    case 'b': /* a bitfield in a union (in a struct: add_bits): an int of ceil(n/8) bytes */
        { int n = atoi(p); p = skip_digits(p); t->kind = K_INT; t->size = (u16)((n + 7) / 8); t->align = 1; }
        break;
    case '[': {
        int n = atoi(p);
        p = skip_digits(p);
        aty el;
        if (*p == ']') parse_type("w", &el); /* the columns of a simd matrix: `{?=[4]}`, see vec_fix */
        else p = parse_type(p, &el);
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
        if (*p == close && !is_union && p[-2] == '?') { /* `{?=}`: a simd_quatf, or a struct of a few vectors (vec_fix) */
            p++;
            t->kind = K_VEC;
            t->size = t->align = 16;
            break;
        }
        u16 off = 0, maxsz = 0;
        while (*p && *p != close) {
            if (*p == '"') { p++; while (*p && *p != '"') p++; if (*p) p++; continue; }
            if (!is_union && *p == 'b') { /* bitfields next to each other share their bytes */
                unsigned bits = 0;
                while (*p == 'b') {
                    bits += (unsigned)atoi(p + 1);
                    p = skip_digits(p + 1);
                    if (*p == '"') { p++; while (*p && *p != '"') p++; if (*p) p++; }
                }
                if (bits) off = add_bits(t, off, bits);
                continue;
            }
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

/* One argument of an encoding, with its offset. An array parameter is an address in C, but @encode gives the declared
 * array; only a member of a struct or union is the array itself. Read as a value, it shifted the arguments of
 * -[NSView getRectsExposedDuringLiveResize:count:] (NSRect[4]): Finder crashed on every double-click on its title bar. */
static const char *parse_arg(const char *p, aty *t) {
    int array = *skip_quals(p) == '[';
    p = skip_digits(parse_type(p, t));
    if (array) *t = (aty){.kind = K_INT, .size = 8, .align = 8};
    return p;
}

/* @encode writes nothing for a vector, so a struct of them shows only how many an array has: `{?=[4]}` is a
 * simd_float4x4 as well as a float4x2 or a double4x4. The size the offsets around the argument leave for it says which.
 * SceneKit's simdTransform, MDLTransform's matrix and ARKit's are all float4x4, which is what a return value (it has no
 * size) is taken for. On arm64 up to four vectors travel in v registers, on x86_64 more than one goes in memory. */
static void vec_fix(aty *t, int size) {
    int blank = t->kind == K_VEC || (t->kind == K_STRUCT && t->nleaf && t->l[0].kind == K_VEC);
    if (!blank || size <= 0 || size == t->size) return;
    int n = t->kind == K_VEC ? size / 16 : t->nleaf, es = size / n;
    if (n > 4 || es * n != size || (es != 8 && es != 16 && es != 32)) { t->bad |= 1; return; }
    memset(t, 0, sizeof *t);
    t->kind = K_STRUCT;
    t->size = (u16)size;
    t->align = es < 16 ? 8 : 16;
    if (es == 32) /* double3 and double4 columns are no short vectors: memory on both sides */
        for (int i = 0; i < 2 * n; i++) add_leaf(t, (u16)(16 * i), K_INT, 8);
    else
        for (int i = 0; i < n; i++) add_leaf(t, (u16)(es * i), K_VEC, (u8)es);
}

/* Method encoding: ret, then args, each followed by an offset. */
static int parse_sig(const char *enc, asig *s) {
    memset(s, 0, sizeof *s);
    const char *p = parse_type(enc, &s->ret);
    int total = atoi(p), prev = 0;
    p = skip_digits(p);
    while (*p) {
        if (s->nargs >= MAXARG) return -1;
        aty *a = &s->args[s->nargs];
        p = parse_arg(p, a);
        if (a->kind == K_VOID) return -1;
        const char *d = p;
        while (d > enc && d[-1] >= '0' && d[-1] <= '9') d--;
        int off = atoi(d);
        if (s->nargs) vec_fix(a - 1, off - prev);
        prev = off;
        s->nargs++;
    }
    if (s->nargs) vec_fix(&s->args[s->nargs - 1], total - prev);
    /* a struct over 16 bytes goes in memory on both sides, whatever its members are (SIUserCtxCreate's 1104-byte
     * argument has 138): only its size and alignment are used, so too many members is no fault there */
    if (ty_unusable(&s->ret)) return -1;
    for (int i = 0; i < s->nargs; i++) if (ty_unusable(&s->args[i])) return -1;
    return 0;
}

/* ---------- classification ---------- */

static int is_fp(const aty *t) { return t->kind == K_FLOAT || t->kind == K_DOUBLE || t->kind == K_VEC; }
/* a 16-byte vector, alone or as a struct's only member: one whole xmm register on x86_64 */
static int is_vec(const aty *t) { return t->kind == K_VEC || (t->kind == K_STRUCT && t->nleaf == 1 && t->l[0].kind == K_VEC && t->size == 16); }

/* arm64 homogeneous float or vector aggregate: returns member count (1..4) or 0 */
static int hfa(const aty *t, u8 *fk) {
    if (t->kind != K_STRUCT || t->nleaf == 0 || t->nleaf > 4) return 0;
    u8 k = t->l[0].kind;
    if (k != K_FLOAT && k != K_DOUBLE && k != K_VEC) return 0;
    for (int i = 0; i < t->nleaf; i++)
        if (t->l[i].kind != k) return 0;
    if (t->size != t->nleaf * t->l[0].size) return 0;
    *fk = k;
    return t->nleaf;
}

/* x86 classes per eightbyte: 0 = INTEGER, 1 = SSE. Returns number of eightbytes, or 0
 * for MEMORY. */
static int x86_classes(const aty *t, u8 cls[2]) {
    if (t->kind == K_INT) { cls[0] = 0; return 1; }
    if (is_fp(t) || is_vec(t)) { cls[0] = 1; return 1; } /* a vector is SSE and SSEUP: the callers move all 16 bytes */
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
        if (is_fp(t)) {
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

/* A vector goes in v registers, or on the stack at its own alignment, like a float. */
/* Read one argument of type t from arm state into buf (t->size bytes). */
static void arm_read(cpu_t *c, armcur *a, const aty *t, u8 *buf) {
    u8 fk;
    int k;
    if (t->kind == K_INT) {
        if (a->ngrn < 8) { memcpy(buf, &c->x[a->ngrn++], t->size); return; }
        u64 al = t->size; a->nsaa = (a->nsaa + al - 1) & ~(al - 1);
        memcpy(buf, (void *)a->nsaa, t->size); a->nsaa += t->size; return;
    }
    if (is_fp(t)) {
        if (a->nsrn < 8) { memcpy(buf, &c->v[a->nsrn++], t->size); return; }
        u64 al = t->size; a->nsaa = (a->nsaa + al - 1) & ~(al - 1);
        memcpy(buf, (void *)a->nsaa, t->size); a->nsaa += t->size; return;
    }
    if ((k = hfa(t, &fk))) {
        int es = t->l[0].size;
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
    if (is_fp(t)) {
        if (a->nsrn < 8) { c->v[a->nsrn].q = 0; memcpy(&c->v[a->nsrn++], buf, t->size); return; }
        u64 al = t->size; a->nsaa = (a->nsaa + al - 1) & ~(al - 1);
        memcpy((void *)a->nsaa, buf, t->size); a->nsaa += t->size; return;
    }
    if ((k = hfa(t, &fk))) {
        int es = t->l[0].size;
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
    if (is_fp(t)) { c->v[0].q = 0; memcpy(&c->v[0], buf, t->size); return; }
    if ((k = hfa(t, &fk))) {
        int es = t->l[0].size;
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
    if (is_fp(t)) { memcpy(buf, &c->v[0], t->size); return; }
    if ((k = hfa(t, &fk))) {
        int es = t->l[0].size;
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
    if (is_vec(t) && x->fp < 8) { memcpy(&f->xmm[x->fp++], buf, 16); return; }
    u8 cls[2];
    int n = x86_classes(t, cls);
    if (n && !is_vec(t)) {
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
    if (is_vec(t) && x->fp < 8) { memcpy(buf, &f->xmm[x->fp++], 16); return; }
    u8 cls[2];
    int n = x86_classes(t, cls);
    if (n && !is_vec(t)) {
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

/* The x86 stack words a call may have. SIUserCtxCreate passes a 1104-byte struct by value: 147 with its other arguments. */
#define XSTK 512

/* Call x86 `target` with signature s, taking arguments from the arm state.
 * stret_target: used instead when the return is in memory (objc_msgSend_stret), or 0.
 * kinds: the nva variadic arguments that follow ('i', 'd' or 'L'; NULL: all 'i'), each in a word of the arm stack after the
 * fixed ones. */
static void call_typed_va(cpu_t *c, u64 target, u64 stret_target, const asig *s, const char *kinds, int nva) {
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
    u64 stk[XSTK];
    xcur x = {0, 0, stk, 0, XSTK};
    u8 retbuf[512] __attribute__((aligned(16)));
    int mem = ret_in_memory(&s->ret);
    if (mem) {
        if (s->ret.size > sizeof retbuf) abort();
        f.gpr[x.gp++] = (u64)retbuf;
        if (stret_target) target = stret_target;
    }
    for (int i = 0; i < s->nargs; i++)
        x86_put(&f, &x, &s->args[i], argp[i]);
    const u64 *va = (const u64 *)((a.nsaa + 7) & ~7ull);
    for (int i = 0; i < nva && x.nstk + 3 <= XSTK; i++) {
        char k = kinds ? kinds[i] : 'i';
        if (k == 'L') {
            /* x86_64 passes a long double in memory, 16-byte aligned (stk[0] is at the callee's rsp) */
            double d;
            memcpy(&d, &va[i], 8);
            long double v = d;
            if (x.nstk & 1) stk[x.nstk++] = 0;
            memset(&stk[x.nstk], 0, 16);
            memcpy(&stk[x.nstk], &v, 10);
            x.nstk += 2;
        } else if (k == 'd' && x.fp < 8) f.xmm[x.fp++].d[0] = va[i];
        else if (k != 'd' && x.gp < 6) f.gpr[x.gp++] = va[i];
        else stk[x.nstk++] = va[i];
    }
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
    if (is_vec(&s->ret)) {
        memcpy(retbuf, &f.oxmm[0], 16);
    } else if (!mem) {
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

static void call_typed(cpu_t *c, u64 target, u64 stret_target, const asig *s) {
    call_typed_va(c, target, stret_target, s, NULL, 0);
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

/* Kinds of the variadic arguments of a printf/NSString format: 'i', 'd', or 'L' for a long double (%Lf: a double on
 * arm64, an x87 one in memory on x86_64). Returns the count, or -1. */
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
        int ld = 0;
        for (; *p && strchr("hlqLzjtv", *p); p++) ld |= *p == 'L';
        char k;
        switch (*p) {
        case 'a': case 'A': k = coreutils ? 'i' : ld ? 'L' : 'd'; break; /* CoreUtils %a: a pointer to a network address */
        case 'f': case 'F': case 'e': case 'E': case 'g': case 'G': k = ld ? 'L' : 'd'; break;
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

/* The pointers a scanf format takes: 'i', or 'L' for a long double's (%Lf). Returns the count, or -1. */
static int scanf_kinds(const char *f, char *kinds, int max) {
    int n = 0, maxpos = 0;
    char pos[64] = {0};
    for (const char *p = f; *p; p++) {
        if (*p != '%') continue;
        p++;
        if (*p == '%') continue;
        int position = 0, num = 0;
        const char *q = p;
        while (*q >= '0' && *q <= '9') num = num * 10 + (*q++ - '0');
        if (*q == '$' && num) { position = num; p = q + 1; }
        int skip = *p == '*'; /* assignment suppressed: no argument */
        if (skip) p++;
        while (*p >= '0' && *p <= '9') p++;
        int ld = 0;
        for (; *p && strchr("hlqLzjt", *p); p++) ld |= *p == 'L';
        if (!*p) return -1;
        if (*p == '[') { /* a scanset: a ']' right after the '[' or '[^' is one of its characters */
            p++;
            if (*p == '^') p++;
            if (*p == ']') p++;
            while (*p && *p != ']') p++;
            if (!*p) return -1;
        }
        if (skip) continue;
        char k = ld && strchr("aAeEfFgG", *p) ? 'L' : 'i';
        if (position) { if (position < 64) pos[position] = k; if (position > maxpos) maxpos = position; }
        else if (n < max) kinds[n++] = k;
    }
    if (maxpos) {
        for (int i = 1; i <= maxpos && i <= max; i++) kinds[i - 1] = pos[i] ? pos[i] : 'i';
        return maxpos;
    }
    return n;
}

/* Format flavors (bridge.rs FMT_FAMILY, aot_call_fmt's objc_fmt): */
enum { F_C, F_CF, F_COREUTILS, F_XPC, F_SCANF, F_WPRINTF, F_WSCANF };

static void *rt_sym(const char *name) {
    void *p = dlsym(RTLD_DEFAULT, name);
    return p;
}

#define VA_MAX 256

/* Call a variadic x86 function: `fixed` integer arguments from x0.., then the n arm stack words va typed by kinds. */
static void call_va_words(cpu_t *c, u64 target, u32 fixed, const char *kinds, int n, const u64 *va) {
    xframe f;
    memset(&f, 0, sizeof f);
    u64 stk[VA_MAX + 8];
    int ns = 0, gp = 0, fp = 0;
    for (u32 i = 0; i < fixed && i < 8; i++) {
        if (gp < 6) f.gpr[gp++] = c->x[i];
        else stk[ns++] = c->x[i];
    }
    for (int i = 0; i < n && ns + 3 <= VA_MAX + 8; i++) {
        u64 w = va[i];
        if (kinds[i] == 'L') {
            /* x86_64 passes a long double in memory, 16-byte aligned (stk[0] is at the callee's rsp) */
            double d;
            memcpy(&d, &w, 8);
            long double v = d;
            ns += ns & 1;
            memset(&stk[ns], 0, 16);
            memcpy(&stk[ns], &v, 10);
            ns += 2;
        } else if (kinds[i] == 'd') {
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

static void call_va(cpu_t *c, u64 target, u32 fixed, const char *kinds, int n) {
    call_va_words(c, target, fixed, kinds, n, (const u64 *)c->sp);
}

/* XPC dictionary fillers (IMInsert...ToXPCDictionary, APSInsert...): (dict, key, value, key, value, ..., NULL).
 * A value may be nil or 0, so only a key ends the list. dbl: the values are read as double. They return BOOL. */
void aot_call_pairs(cpu_t *c, u64 target, u32 fixed, u32 dbl) {
    /* a callee that was translated too (a library the app brings, translated beside it) is arm code: it reads the
     * variadic part from the arm stack, where the caller left it */
    if (aot_is_entry(target)) {
        aot_call_generic(c, target);
        return;
    }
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
 * 2 a CoreUtils C format, 3 an XPC one, 4 a scanf format, 5 a wchar_t printf one, 6 a wchar_t scanf one (F_*).
 * kinds holds 64. */
static int fmt_args(const char *fs, u32 objc_fmt, char *kinds) {
    char tmp[4096], *heap = NULL;
    if ((objc_fmt == F_WPRINTF || objc_fmt == F_WSCANF) && fs) {
        /* a wchar_t format: the conversions are all ASCII, anything else can stand as '?' */
        const u32 *w = (const u32 *)fs;
        size_t len = 0;
        while (w[len]) len++;
        char *nf = len < sizeof tmp ? tmp : (heap = malloc(len + 1));
        if (!nf) return 0;
        for (size_t i = 0; i < len; i++) nf[i] = w[i] < 0x80 ? (char)w[i] : '?';
        nf[len] = 0;
        fs = nf;
    }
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
    int n = !fs ? -1
            : objc_fmt == F_XPC ? xpc_kinds(fs, kinds, 56)
            : objc_fmt == F_SCANF || objc_fmt == F_WSCANF ? scanf_kinds(fs, kinds, 56)
                                                           : fmt_kinds(fs, kinds, 56, cu);
    free(heap);
    if (n < 0) n = 0;
    /* CoreUtils extensions can take several arguments each (%H: pointer, length, limit). Extra trailing integer
     * words are harmless, missing ones are not. */
    for (int i = 0; cu && fs && i < 8; i++) kinds[n++] = 'i';
    return n;
}

/* scanf stores the 10 bytes of an x87 long double where the arm code has an 8-byte double. Each %L pointer in w is
 * pointed at a long double of ours holding the double's value; ld_out converts back what the call changed. */
typedef struct ldtmp {
    int n;
    u64 arm[64];
    long double v[64], was[64];
} ldtmp;

static void ld_in(ldtmp *t, u64 *w, const char *kinds, int n) {
    t->n = 0;
    for (int i = 0; i < n && t->n < 64; i++) {
        if (kinds[i] != 'L' || !w[i]) continue;
        double d;
        memcpy(&d, (void *)w[i], 8);
        int k = t->n++;
        t->arm[k] = w[i];
        t->v[k] = t->was[k] = d;
        w[i] = (u64)&t->v[k];
    }
}

static void ld_out(cpu_t *c, ldtmp *t) {
    if (CEXC(c)) return;
    for (int k = 0; k < t->n; k++) {
        if (!memcmp(&t->v[k], &t->was[k], 10)) continue;
        double d = (double)t->v[k];
        memcpy((void *)t->arm[k], &d, 8);
    }
}

static int has_ld(const char *kinds, int n) {
    return n > 0 && memchr(kinds, 'L', (size_t)n) != NULL;
}

void aot_call_vaint(cpu_t *c, u64 target, u32 nfixed);

/* fixed: number of leading integer arguments in x0.. (including self/_cmd for messages);
 * fmtreg: index of the format argument; objc_fmt: see fmt_args. */
void aot_call_fmt(cpu_t *c, u64 target, u32 fixed, u32 fmtreg, u32 objc_fmt) {
    /* a callee that was translated too (a library the app brings, translated beside it) is arm code: it reads the
     * variadic part from the arm stack, where the caller left it */
    if (aot_is_entry(target)) {
        aot_call_generic(c, target);
        return;
    }
    char kinds[64];
    int n = fmt_args((const char *)c->x[fmtreg], objc_fmt, kinds);
    if (objc_fmt == F_SCANF || objc_fmt == F_WSCANF) {
        /* only pointers: without a %L the call goes as it always has */
        if (!has_ld(kinds, n)) {
            aot_call_vaint(c, target, fixed);
            return;
        }
        u64 w[64];
        memcpy(w, (void *)c->sp, (size_t)n * 8);
        ldtmp t;
        ld_in(&t, w, kinds, n);
        char ints[64];
        memset(ints, 'i', sizeof ints);
        call_va_words(c, target, fixed, ints, n, w);
        ld_out(c, &t);
        return;
    }
    call_va(c, target, fixed, kinds, n);
}

typedef struct xva { u32 gp, fp; void *ov, *rs; } xva;

/* The x86 va_list for the arm one (a pointer to 8-byte slots) of a printf or scanf call. An x86 va_list whose register
 * areas are used up reads the slots the same way, except a long double: x86 wants it 16-byte aligned and 16 bytes
 * wide (printf), or stores 10 bytes through its pointer (scanf). Only a format with a %L gets a converted copy of the
 * slots, in area (3 * 64 words, 16-byte aligned), with t for ld_out. */
static void va_for(xva *va, const u64 *arm, const char *kinds, int n, u32 flavor, u64 *area, ldtmp *t) {
    *va = (xva){ 48, 304, (void *)arm, 0 };
    t->n = 0;
    if (!has_ld(kinds, n)) return;
    va->ov = area;
    if (flavor == F_SCANF || flavor == F_WSCANF) {
        memcpy(area, arm, (size_t)n * 8);
        ld_in(t, area, kinds, n);
        return;
    }
    int na = 0;
    for (int i = 0; i < n; i++) {
        if (kinds[i] != 'L') {
            area[na++] = arm[i];
            continue;
        }
        double d;
        memcpy(&d, &arm[i], 8);
        long double v = d;
        na += na & 1;
        memset(&area[na], 0, 16);
        memcpy(&area[na], &v, 10);
        na += 2;
    }
}

/* A printf or scanf that takes a va_list (vprintf, vsscanf, CFStringCreateWithFormatAndArguments ...): the va_list in
 * x[k], the format in x[k-1]. */
void aot_call_valist(cpu_t *c, u64 target, u32 k, u32 flavor) {
    char kinds[64];
    int n = fmt_args((const char *)c->x[k - 1], flavor, kinds);
    /* a recompiled callee is arm code (as Kind::TakesVaList, which this was before it read formats) */
    if (aot_is_entry(target)) n = 0;
    u64 area[3 * 64] __attribute__((aligned(16)));
    ldtmp t;
    xva va;
    va_for(&va, (const u64 *)c->x[k], kinds, n, flavor, area, &t);
    c->x[k] = (u64)&va;
    aot_call_generic(c, target);
    ld_out(c, &t);
}

/* A variadic printf or scanf passed on to its va_list twin fn (Kind::VaFmtVia; printf -> vprintf): x[0..n) the fixed
 * arguments, the format last, and the arm variadic slots at sp are the va_list. A direct call, as the plain VaList
 * bridge makes. */
void aot_call_vafmt(cpu_t *c, u64 fn, u32 n, u32 flavor) {
    char kinds[64];
    int nk = fmt_args((const char *)c->x[n - 1], flavor, kinds);
    u64 area[3 * 64] __attribute__((aligned(16)));
    ldtmp t;
    xva va;
    va_for(&va, (const u64 *)c->sp, kinds, nk, flavor, area, &t);
    u64 *x = c->x, r;
    switch (n) {
    case 1: r = ((u64(*)(u64, xva *))fn)(x[0], &va); break;
    case 2: r = ((u64(*)(u64, u64, xva *))fn)(x[0], x[1], &va); break;
    case 3: r = ((u64(*)(u64, u64, u64, xva *))fn)(x[0], x[1], x[2], &va); break;
    case 4: r = ((u64(*)(u64, u64, u64, u64, xva *))fn)(x[0], x[1], x[2], x[3], &va); break;
    default: r = ((u64(*)(u64, u64, u64, u64, u64, xva *))fn)(x[0], x[1], x[2], x[3], x[4], &va); break;
    }
    c->x[0] = r;
    ld_out(c, &t);
}

/* nexttowardf(float, long double): x86_64's takes an x87 value, arm code passes a double (bound by x86names.rs) */
float nexttowardf(float, long double);
float aot_nexttowardf(float x, double y) {
    return nexttowardf(x, (long double)y);
}

/* ---------- Objective-C messages ---------- */

typedef struct objc_super_s { u64 receiver, cls; } objc_super_s;

typedef struct tentry {
    void (*fn)(cpu_t *, u32);
    u64 entry;
    const char *enc;
    asig *sig;
} tentry;

enum { P_GENERIC, P_TYPED, P_VAINT, P_VAFMT, P_VACFMT, P_RETEXT, P_TAKESVA, P_MAYFMT, P_GETIMP, P_VARIADIC, P_VATWIN };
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

/* Variadic methods whose arguments only the callee knows the types of: iWork's property maps take property, value, property,
 * value ..., where the property says whether its value is an int, a double or an object. Their va_list twin does the same and
 * can be given the arm stack whole; the class method is a new object made with it, autoreleased. */
static const struct { const char *cls, *sel, *twin; int make; } class_vatwin[] = {
    { "TSSPropertyMap", "initWithPropertiesAndValues:", "initWithFirstKey:andArgumentList:", 0 },
    { "TSSPropertyMap", "propertyMapWithPropertiesAndValues:", "initWithFirstKey:andArgumentList:", 1 },
};

static int is_kind(u64 cls, const char *name) {
    static const char *(*clsname)(u64);
    static u64 (*superclass)(u64);
    if (!clsname) {
        superclass = rt_sym("class_getSuperclass");
        clsname = rt_sym("class_getName");
    }
    for (; cls; cls = superclass(cls))
        if (!strcmp(clsname(cls), name)) return 1;
    return 0;
}

/* Does the x86_64 function at p take a variadic part? @encode does not say so for a method, but the code does: a function
 * that reads its variadic arguments starts by saving xmm0-xmm7 for the va_list, behind `test al, al; je`. This walks the
 * pushes, moves and stack adjustments of a prologue; any other instruction (a call, a jump, a return) ends it with no. So
 * it only reads what a call would run. find_objc_variadics.py has the same walk and lists such methods. */
static int variadic_code(const u8 *p) {
    const u8 *end = p + 256;
    int tested = 0;
    while (p < end) {
        if (p[0] == 0x84 && p[1] == 0xc0 && (p[2] == 0x74 || (p[2] == 0x0f && p[3] == 0x84))) {
            p += p[2] == 0x74 ? 4 : 8;
            tested = 1;
            continue;
        }
        if (tested && p[0] == 0x0f && p[1] == 0x29) return 1;
        if (p[0] == 0xf3 && p[1] == 0x0f && p[2] == 0x1e && p[3] == 0xfa) { /* endbr64 */
            p += 4;
            continue;
        }
        int wide = 0, imm = 0;
        if (*p == 0x66 || *p == 0xf2 || *p == 0xf3) p++; /* movsd and movss keep a fixed argument */
        if ((*p & 0xf0) == 0x40) wide = *p++ & 8;
        u8 op = *p++;
        if ((op & 0xf8) == 0x50) continue; /* push */
        if ((op & 0xf8) == 0xb8 && !wide) { /* mov r32, imm32 */
            p += 4;
            continue;
        }
        if (op == 0x0f && strchr("\x10\x11\x1f\x28\x29\x57\x6f\x7e\x7f\xd6", (char)*p) && *p) { /* moves, xorps, nop */
            p++;
            op = 0x89;
        }
        switch (op) {
        case 0x89: case 0x8b: case 0x8d: case 0x88: case 0x8a: case 0x31: case 0x63: case 0x85: break;
        case 0x83: imm = 1; break;
        case 0x81: case 0xc7: imm = 4; break;
        default: return 0;
        }
        int mod = *p >> 6, rm = *p & 7;
        p++;
        if (mod != 3) {
            if (rm == 4 && (*p++ & 7) == 5 && !mod) mod = 2;
            p += mod == 2 || (!mod && rm == 5) ? 4 : mod;
        }
        p += imm;
    }
    return 0;
}

/* The last argument of a method: 1 an object, 0 a C string, -1 neither. */
static int last_arg(const char *enc, int nargs) {
    const char *q = skip_digits(parse_type(enc, &(aty){0})), *last = q;
    for (int i = 0; i < nargs; i++) {
        last = skip_quals(q);
        q = parse_arg(q, &(aty){0});
    }
    return nargs < 3 ? -1 : *last == '*' ? 0 : *last == '@' && last[1] != '?' ? 1 : -1;
}

static int find_vatwin(u64 cls, const char *name) {
    for (int i = 0; i < (int)(sizeof class_vatwin / sizeof *class_vatwin); i++)
        if (!strcmp(class_vatwin[i].sel, name) && is_kind(cls, class_vatwin[i].cls)) return i;
    return -1;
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
    for (int i = 0; i < s->nargs; i++)
        if (s->args[i].kind != K_INT) return;
    int last = last_arg(enc, s->nargs);
    if (last < 0) return;
    p->kind = P_MAYFMT;
    p->a = s->nargs;
    p->b = last;
}

/* The encoding of a message the receiver's class has no method for, from the signature it gives the forwarding machinery,
 * which asks for it next: a proxy (NSUndoManager's, NSXPCConnection's, a mock) of an object whose method takes or
 * returns structs. Null if there is none. The caller frees it. */
static char *forwarded_types(u64 self, u64 cls, u64 sel) {
    static u64 (*send)(u64, u64, u64);
    static u64 (*reg)(const char *);
    static void *(*getmethod)(u64, u64);
    if (!reg) {
        send = rt_sym("objc_msgSend");
        getmethod = rt_sym("class_getInstanceMethod");
        reg = rt_sym("sel_registerName");
    }
    if (!getmethod(cls, reg("methodSignatureForSelector:"))) return NULL;
    u64 s = send(self, reg("methodSignatureForSelector:"), sel);
    if (!s) return NULL;
    char *e = calloc(1, 4096);
    size_t n = strlcpy(e, (const char *)send(s, reg("methodReturnType"), 0), 1024);
    u64 args = send(s, reg("numberOfArguments"), 0);
    for (u64 i = 0; i < args && n < 4000; i++) { /* an offset ends each type */
        n += strlcpy(e + n, "0", 4096 - n);
        n += strlcpy(e + n, (const char *)send(s, reg("getArgumentTypeAtIndex:"), i), 4096 - n);
    }
    if (n < 4000) {
        e[n] = '0';
        return e;
    }
    free(e);
    return NULL;
}

/* The plan of a method: of class cls and selector sel, or m itself when the caller has that (cls may then be 0). self: a
 * receiver to ask when the class has no such method, or 0. imp: its code, 0 for the one it has now. */
static plan *make_plan(u64 self, u64 cls, u64 sel, void *m, u64 imp) {
    static void *(*getClassMethodish)(u64, u64);
    static const char *(*typeenc)(void *);
    static const char *(*selname)(u64);
    static u64 (*impof)(void *);
    if (!getClassMethodish) {
        impof = rt_sym("method_getImplementation");
        getClassMethodish = rt_sym("class_getInstanceMethod");
        typeenc = rt_sym("method_getTypeEncoding");
        selname = rt_sym("sel_getName");
    }
    plan *p = calloc(1, sizeof *p);
    p->cls = cls;
    p->sel = sel;
    p->kind = P_GENERIC;
    const char *sn = selname ? selname(sel) : NULL;
    if (sn && (!strcmp(sn, "methodForSelector:") || !strcmp(sn, "instanceMethodForSelector:"))) {
        p->kind = P_GETIMP;
        p->a = sn[0] == 'i';
        return p;
    }
    const varsel *vs = sn ? find_varsel(sn) : NULL;
    if (vs) {
        p->kind = !vs->fmt ? P_VAINT : vs->kind == 1 ? P_VACFMT : P_VAFMT;
        p->a = 2 + vs->fixed;
        p->b = vs->fmt ? 1 + vs->fmt : 0;
        return p;
    }
    int tw = sn ? find_vatwin(cls, sn) : -1;
    if (tw >= 0) {
        p->kind = P_VATWIN;
        p->a = tw;
        return p;
    }
    if (!m && cls && getClassMethodish) m = getClassMethodish(cls, sel);
    const char *enc = m ? typeenc(m) : NULL;
    if (!m && self && sn) enc = forwarded_types(self, cls, sel); /* kept: the plan is */
    if (enc && strstr(enc, "{__va_list_tag=")) {
        /* a va_list parameter (initWithFormat:arguments: and friends): the arm one is a pointer to the
           stack slots, the x86 one a pointer to a __va_list_tag. Find its register; every argument
           before it must be an integer or pointer. */
        const char *q = skip_digits(parse_type(enc, &(aty){0}));
        for (int i = 0; *q && i < 8; i++) {
            if (!strncmp(skip_quals(q), "[1{__va_list_tag=", 17)) { p->kind = P_TAKESVA; p->a = i; break; }
            aty t;
            q = parse_arg(q, &t);
            if (t.kind != K_INT) break;
        }
        if (p->kind == P_TAKESVA) return p;
    }
    if (enc && parse_sig(enc, &p->sig) == 0) {
        /* Variadic, and no table names it: revisiond died in +[PQLFormatInjection formatInjection:], whose arguments stayed
         * on the arm stack. The selector alone would not do: `execute:` and `log:` are plain methods elsewhere. */
        if (!imp && m && impof) imp = impof(m);
        if (imp && !aot_is_entry(imp) && variadic_code((const u8 *)imp)) {
            p->kind = P_VARIADIC;
            p->a = p->sig.nargs;
            p->b = last_arg(enc, p->sig.nargs);
            return p;
        }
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

/* self: the receiver, or 0 when the lookup does not start at its class */
static plan *get_plan(u64 self, u64 cls, u64 sel) {
    u64 h = ((cls >> 4) ^ (sel >> 3) * 0x9E3779B97F4A7C15ull) >> 52;
    h &= NBUCKET - 1;
    for (plan *p = __atomic_load_n(&buckets[h], __ATOMIC_ACQUIRE); p; p = p->next)
        if (p->cls == cls && p->sel == sel) return p;
    plan *p = make_plan(self, cls, sel, NULL, 0); /* sends messages: not under the lock */
    pthread_mutex_lock(&plan_lock);
    for (plan *q = buckets[h]; q; q = q->next)
        if (q->cls == cls && q->sel == sel) { pthread_mutex_unlock(&plan_lock); return q; }
    p->next = buckets[h];
    __atomic_store_n(&buckets[h], p, __ATOMIC_RELEASE);
    pthread_mutex_unlock(&plan_lock);
    return p;
}

static void ret_ext(cpu_t *c, const aty *t) {
    if (t->size == 1) c->x[0] = t->sgn ? (u64)(u32)(i32)(i8)c->x[0] : (u64)(u8)c->x[0];
    else if (t->size == 2) c->x[0] = t->sgn ? (u64)(u32)(i32)(i16)c->x[0] : (u64)(u16)c->x[0];
}

/* Methods that arm code calls through their IMP: a method swizzle calls the implementation it replaced, which is x86 code
 * with nothing at the call (`ldr x3, [x20]; blr x3`) that tells its arguments, and no name dladdr knows. So the plan is kept
 * from where the program got the IMP (aot_get_imp), for every IMP that a plain call would not do for. MenuBarAgent's block
 * for -[NSViewBackingLayer setTransform:] calls AppKit's: that read its 128-byte matrix from x6, x7 and the arm stack, two
 * words off, WindowServer could not invert it and drew no menu bar. */
#define NIMP 256
typedef struct impent { u64 imp; plan *p; struct impent *next; } impent;
static impent *imps[NIMP];
static unsigned imp_slot(u64 imp) { return (unsigned)((imp >> 4) * 2654435761u >> 16) % NIMP; }
static impent *imp_find(u64 imp) {
    for (impent *e = __atomic_load_n(&imps[imp_slot(imp)], __ATOMIC_ACQUIRE); e; e = e->next)
        if (e->imp == imp) return e;
    return NULL;
}

/* The IMP in x0, just returned by its getter. Finding its method can run arm code of this image (+resolveInstanceMethod:)
 * on this cpu_t: x0 is put back. */
static void imp_note(cpu_t *c, u64 cls, u64 sel, void *m) {
    u64 imp = c->x[0];
    /* the forwarder stands for methods of every type */
    static u64 fwd;
    if (!__atomic_load_n(&fwd, __ATOMIC_RELAXED)) {
        u64 f = (u64)dlsym(RTLD_DEFAULT, "_objc_msgForward");
        __atomic_store_n(&fwd, f ? f : 1, __ATOMIC_RELAXED);
    }
    if (!imp || !sel || imp == __atomic_load_n(&fwd, __ATOMIC_RELAXED) || aot_is_entry(imp)) return;
    plan *p = make_plan(0, cls, sel, m, imp); /* m may have new code by now */
    c->x[0] = imp;
    pthread_mutex_lock(&plan_lock);
    impent *e = imp_find(imp);
    if (e) __atomic_store_n(&e->p, p, __ATOMIC_RELEASE); /* a freed block trampoline comes back for another method */
    else if (p->kind != P_GENERIC && (e = malloc(sizeof *e))) {
        impent **h = &imps[imp_slot(imp)];
        *e = (impent){ imp, p, *h };
        __atomic_store_n(h, e, __ATOMIC_RELEASE);
    }
    pthread_mutex_unlock(&plan_lock);
}

/* The imports that give a program an IMP. how: 0 class_getMethodImplementation(cls, sel), 1 method_getImplementation(m),
 * 2 method_setImplementation(m, imp) and 3 class_replaceMethod(cls, sel, imp, types), which return the former one. */
void aot_get_imp(cpu_t *c, u64 target, u32 how) {
    u64 cls = c->x[0], sel = c->x[1];
    void *m = NULL;
    if (how == 1 || how == 2) {
        static u64 (*getname)(u64);
        if (!getname) getname = rt_sym("method_getName");
        m = (void *)cls;
        cls = 0;
        sel = m ? getname((u64)m) : 0;
    }
    aot_call_generic(c, target);
    imp_note(c, cls, sel, m);
}

static void run_plan(cpu_t *c, u64 target, u64 stret_target, plan *p);

/* A call through a pointer: made here (1) if the target is such an IMP. */
int aot_call_imp(cpu_t *c, u64 target) {
    impent *e = imp_find(target);
    if (!e) return 0;
    /* a block of this image behind an imp_implementationWithBlock trampoline: called straight, as aot_msgsend does */
    static u64 (*getblock)(u64);
    if (!getblock) getblock = rt_sym("imp_getBlock");
    u64 b = getblock ? getblock(target) : 0;
    void (*fn)(cpu_t *, u32);
    u32 entry;
    if (b && aot_find_fn(*(u64 *)(b + 16) /* Block_layout.invoke */, &fn, &entry)) {
        c->x[1] = c->x[0];
        c->x[0] = b;
        fn(c, entry);
        return 1;
    }
    run_plan(c, target, target, __atomic_load_n(&e->p, __ATOMIC_ACQUIRE));
    return 1;
}

/* objc_msgSend (sup 0), objc_msgSendSuper2 (1) and objc_msgSendSuper (2) from lifted code. The supers get an
 * objc_super * in x0; objc_msgSendSuper2's class is the caller's own (the lookup starts at its superclass),
 * objc_msgSendSuper's is where the lookup starts. */
void aot_msgsend(cpu_t *c, u64 target, u64 stret_target, int sup) {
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
    if (sup) {
        objc_super_s *s = (objc_super_s *)c->x[0];
        self = s ? s->receiver : 0;
        cls = !s ? 0 : sup == 1 ? superclass(s->cls) : s->cls;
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
    /* sx: the lookup may have run a class's +initialize here, and x1 is what that left */
        plan *p = own ? NULL : get_plan(sup ? 0 : self, cls, sx[1]);
    memcpy(c->x, sx, sizeof sx);
    memcpy(c->v, sv, sizeof sv);
    static int trace = -1;
    if (trace < 0) trace = getenv("AOT_TRACE") != NULL;
    if (trace) {
        static const char *(*selname)(u64);
        static const char *(*clsname)(u64);
        if (!selname) { selname = rt_sym("sel_getName"); clsname = rt_sym("class_getName"); }
        dprintf(2, "[aot] %s[%s %s] kind=%d lr=+0x%llx\n", sup ? "super " : "", clsname(cls), selname(c->x[1]), own ? (blk ? -2 : -1) : p->kind,
                (unsigned long long)(c->x[30] - IMG(0)));
    }
    if (own) {
        if (blk) {
            c->x[1] = self;
            c->x[0] = blk;
        } else if (sup) c->x[0] = self;
        own_fn(c, own_entry);
        return;
    }
    run_plan(c, target, stret_target, p);
}

/* The kinds of the variadic arguments that the last fixed one, f, asks for as a format (kind: see last_arg), 0 without one.
 * It need not be a format: "...format:" may take an NSNumberFormatter's or an AVAudioFormat, and a list of objects may
 * begin with a string. kinds holds 64. */
static int maybe_fmt_args(u64 f, int kind, char *kinds) {
    static u64 (*iskind)(u64, u64);
    static u64 nsstring;
    if (!f || kind < 0) return 0;
    if (!__atomic_load_n(&nsstring, __ATOMIC_ACQUIRE)) {
        u64 (*getcls)(const char *) = rt_sym("objc_getClass");
        __atomic_store_n(&iskind, rt_sym("objc_opt_isKindOfClass"), __ATOMIC_RELAXED);
        __atomic_store_n(&nsstring, getcls ? getcls("NSString") : 0, __ATOMIC_RELEASE);
    }
    if (kind && !(nsstring && (u8)iskind(f, nsstring))) return 0;
    return fmt_args((const char *)f, (u32)kind, kinds);
}

/* A variadic method without a table entry (variadic_code): the last fixed argument may be the format of the others. If it
 * asks for no double, they are taken as integers and pointers whatever it says: a list that ends with nil, say. As
 * aot_call_vaint does, that passes a fair number of words (too many do no harm) and goes on to the first zero one. */
static void call_variadic(cpu_t *c, u64 target, u64 stret_target, const plan *p) {
    const asig *s = &p->sig;
    char kinds[64];
    armcur a = {0, 0, c->sp};
    u8 buf[4096] __attribute__((aligned(16))); /* as call_typed_va's arena */
    u64 f = 0;
    for (int i = 0; i < s->nargs; i++) {
        if (s->args[i].size > sizeof buf) { aot_err("m27aot: variadic method argument too big\n"); abort(); }
        arm_read(c, &a, &s->args[i], buf);
        if (i == s->nargs - 1 && p->b >= 0) memcpy(&f, buf, 8);
    }
    int n = maybe_fmt_args(f, p->b, kinds);
    if (n <= 0 || (!memchr(kinds, 'd', (size_t)n) && !memchr(kinds, 'L', (size_t)n))) {
        const u64 *va = (const u64 *)((a.nsaa + 7) & ~7ull);
        int lim = c->stack_hi > (u64)va ? (int)((c->stack_hi - (u64)va) / 8 < XSTK - 64 ? (c->stack_hi - (u64)va) / 8 : XSTK - 64) : 0;
        n = 0;
        while (n < lim && va[n]) n++;
        n = n < 22 ? 22 : n < lim ? n + 1 : lim;
        call_typed_va(c, target, stret_target, s, NULL, n);
        return;
    }
    call_typed_va(c, target, stret_target, s, kinds, n);
}

/* Call an x86 method (through objc_msgSend, or its IMP itself) the way its plan says. */
static void run_plan(cpu_t *c, u64 target, u64 stret_target, plan *p) {
    switch (p->kind) {
    case P_GETIMP: {
        static u64 (*getclass)(u64);
        if (!getclass) getclass = rt_sym("object_getClass");
        u64 cls = p->a ? c->x[0] : getclass(c->x[0]), sel = c->x[2];
        aot_call_generic(c, target);
        imp_note(c, cls, sel, NULL);
        return;
    }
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
        /* only a string with conversions in it makes this a variadic call, and then the extra arguments do no harm to a
         * method that ignores them */
        char kinds[64];
        int n = maybe_fmt_args(c->x[p->a - 1], p->b, kinds);
        if (n) call_va(c, target, (u32)p->a, kinds, n);
        else aot_call_generic(c, target);
        ret_ext(c, &p->sig.ret);
        return;
    }
    case P_VARIADIC:
        call_variadic(c, target, stret_target, p);
        return;
    case P_VAFMT:
        aot_call_fmt(c, target, (u32)p->a, (u32)p->b, 1);
        return;
    case P_VACFMT:
        aot_call_fmt(c, target, (u32)p->a, (u32)p->b, 0);
        return;
    case P_VATWIN: {
        static u64 (*regsel)(const char *), (*alloc)(u64), (*autorelease)(u64), send, super, super2;
        if (!__atomic_load_n(&send, __ATOMIC_ACQUIRE)) {
            regsel = rt_sym("sel_registerName");
            alloc = rt_sym("objc_alloc");
            autorelease = rt_sym("objc_autorelease");
            super = (u64)rt_sym("objc_msgSendSuper");
            super2 = (u64)rt_sym("objc_msgSendSuper2");
            __atomic_store_n(&send, (u64)rt_sym("objc_msgSend"), __ATOMIC_RELEASE);
        }
        struct { u32 gp, fp; void *ov, *rs; } va = { 48, 304, (void *)c->sp, 0 };
        u64 first = c->x[2]; /* alloc may run arm code (a subclass's allocWithZone:) on this cpu_t */
        if (target == super || target == super2) c->x[0] = ((objc_super_s *)c->x[0])->receiver;
        if (class_vatwin[p->a].make) c->x[0] = alloc(c->x[0]);
        c->x[1] = regsel(class_vatwin[p->a].twin);
        c->x[2] = first;
        c->x[3] = (u64)&va;
        aot_call_generic(c, send);
        if (class_vatwin[p->a].make && !CEXC(c)) c->x[0] = autorelease(c->x[0]);
        return;
    }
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
static void aot_call_special(cpu_t *c, u64 target, csig_cache *cc);
void aot_call_csig(cpu_t *c, u64 target, csig_cache *cc) {
    /* the signature describes the x86_64 convention; a callee that was translated too takes the arm registers as they are */
    if (aot_is_entry(target)) {
        aot_call_generic(c, target);
        return;
    }
    if (cc->enc[0] == '!') {
        aot_call_special(c, target, cc);
        return;
    }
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

/* A call from lifted code to the typed entry of another translated image (a T_ stub: `lea r11, [rip + TE]; jmp
 * aot_enter_typed`, maybe behind the jmp of its patched arm entry): that entry takes the SysV convention of its
 * signature, not the word mapping aot_call_generic uses between translated images, so marshal by the same signature
 * (a block taking an NSRect, called by another image: the rect goes in memory). The other image's own parsed-signature
 * cache is not used: it may be another m27aot's layout. */
int aot_typed_stub_call(cpu_t *c, u64 target) {
    const u8 *p = (const u8 *)target;
    if (p[0] == 0xeb) p += 2 + (i8)p[1];
    if (p[0] == 0xe9) {
        i32 d;
        memcpy(&d, p + 1, 4);
        p += 5 + d;
    }
    if (!(p[0] == 0x4c && p[1] == 0x8d && p[2] == 0x1d && p[7] == 0xe9)) return 0;
    i32 d;
    memcpy(&d, p + 3, 4);
    const tentry *te = (const tentry *)(p + 7 + d);
    asig s;
    if (!te->enc || parse_sig(te->enc, &s) != 0) return 0;
    call_typed(c, target, 0, &s);
    return 1;
}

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
    erec er = {c->erec, (u64)f->rsp - 8, save, save_v, save_sp, c->depth};
    c->erec = &er;
    te->fn(c, (u32)te->entry);
    if (aot_is_go()) aot_go_leave(c);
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
    } else if (is_vec(&s->ret)) {
        f->oxmm[0] = c->v[0];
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

/* ---- memory that translated code would execute ----
 * Translated code cannot run arm64 instructions it makes at run time: a branch into them executes the bytes as x86. So
 * a translated process gets no executable memory of its own making, and a JIT (PCRE2's sljit, LuaJIT, V8, Mono) takes
 * its interpreter path, as it does where the system refuses JIT memory. aot_jit_ok is the one place this is decided; a
 * run-time translator for JIT regions would answer here instead. Only calls from translated code come through here:
 * the runtime's own mmap and the x86 libraries' (JavaScriptCore's JIT, for one) are not affected. */
static int aot_jit_ok(const char *what) {
    static int said;
    if (!__atomic_exchange_n(&said, 1, __ATOMIC_RELAXED)) aot_err("m27aot: JIT denied (%s)\n", what);
    return 0;
}

static int jit_entitlement(u64 name) {
    static const char *(*getptr)(u64, u32);
    static int (*getcs)(u64, char *, long, u32);
    if (!getptr) {
        getcs = rt_sym("CFStringGetCString");
        getptr = rt_sym("CFStringGetCStringPtr");
    }
    char tmp[128];
    const char *s = name && getptr ? getptr(name, 0x08000100) : NULL;
    if (!s && name && getcs && getcs(name, tmp, sizeof tmp, 0x08000100)) s = tmp;
    return s && (!strcmp(s, "com.apple.security.cs.allow-jit") || !strcmp(s, "com.apple.security.cs.allow-unsigned-executable-memory") ||
                 !strcmp(s, "dynamic-codesigning"));
}

/* how: 0 mmap (prot x2, flags x3), 1 mprotect (prot x2), 2 vm_protect / mach_vm_protect (new protection x4),
 * 3 pthread_jit_write_protect_supported_np, 4 SecTaskCopyValueForEntitlement (name x1). */
void aot_jit_call(cpu_t *c, u64 target, u32 how) {
    enum { PROT_EXEC_ = 4, MAP_JIT_ = 0x800, VM_PROT_EXECUTE_ = 4, KERN_PROTECTION_FAILURE_ = 2 };
    if (!aot_is_entry(target)) switch (how) {
        case 0:
            if (((c->x[3] & MAP_JIT_) || (c->x[2] & PROT_EXEC_)) && !aot_jit_ok(c->x[3] & MAP_JIT_ ? "mmap MAP_JIT" : "mmap PROT_EXEC")) {
                errno = c->x[3] & MAP_JIT_ ? EPERM : EACCES;
                c->x[0] = ~0ull; /* MAP_FAILED */
                return;
            }
            break;
        case 1:
            if ((c->x[2] & PROT_EXEC_) && !aot_jit_ok("mprotect PROT_EXEC")) {
                errno = EACCES;
                c->x[0] = (u32)-1;
                return;
            }
            break;
        case 2:
            if ((c->x[4] & VM_PROT_EXECUTE_) && !aot_jit_ok("vm_protect VM_PROT_EXECUTE")) {
                c->x[0] = KERN_PROTECTION_FAILURE_;
                return;
            }
            break;
        case 3:
            if (!aot_jit_ok("pthread_jit_write_protect_supported_np")) {
                c->x[0] = 0;
                return;
            }
            break;
        case 4:
            if (jit_entitlement(c->x[1]) && !aot_jit_ok("SecTaskCopyValueForEntitlement")) {
                c->x[0] = 0; /* not entitled */
                return;
            }
            break;
        }
    aot_call_generic(c, target);
}

/* The same for the raw system calls (svc), as Go and static binaries make them: 1 to refuse (x0 = the errno or
 * kern_return_t, carry set for a BSD call), 0 to let it go. */
int aot_jit_svc(cpu_t *c, i64 n, u64 *carry) {
    switch (n) {
    case 197: /* mmap */
        if (((c->x[3] & 0x800) || (c->x[2] & 4)) && !aot_jit_ok("mmap syscall")) {
            c->x[0] = c->x[3] & 0x800 ? EPERM : EACCES;
            *carry = 1;
            return 1;
        }
        return 0;
    case 74: /* mprotect */
        if ((c->x[2] & 4) && !aot_jit_ok("mprotect syscall")) {
            c->x[0] = EACCES;
            *carry = 1;
            return 1;
        }
        return 0;
    case -14: /* _kernelrpc_mach_vm_protect_trap */
        if ((c->x[4] & 4) && !aot_jit_ok("mach_vm_protect trap")) {
            c->x[0] = 2;
            *carry = 0;
            return 1;
        }
        return 0;
    }
    return 0;
}

/* SSLCipherSuite is uint16_t on arm64 macOS and uint32_t on x86_64 (Security/CipherSuite.h). The SecureTransport calls
 * that pass arrays of it, or a pointer to one, get a buffer of the x86_64 width and the values copied over (KeyEcho
 * callocs SSLGetNumberEnabledCiphers x 2 bytes, and SSLGetEnabledCiphers wrote 4-byte entries into it: a damaged heap).
 *   how 0: SSLGetEnabledCiphers / SSLGetSupportedCiphers (ctx, SSLCipherSuite *out, size_t *n in/out)
 *   how 1: SSLSetEnabledCiphers (ctx, const SSLCipherSuite *in, size_t n)
 *   how 2: SSLGetNegotiatedCipher (ctx, SSLCipherSuite *out)
 * A callee that was recompiled too (aot_is_entry) is arm code and gets the arguments as they are. */
void aot_ssl_cipher(cpu_t *c, u64 target, u32 how) {
    if (aot_is_entry(target)) {
        aot_call_generic(c, target);
        return;
    }
    if (how == 0) {
        uint16_t *arm = (uint16_t *)c->x[1];
        size_t *np = (size_t *)c->x[2];
        size_t cap = np ? *np : 0;
        uint32_t *w = arm && cap ? calloc(cap, sizeof *w) : NULL;
        if (arm && cap && !w) {
            c->x[0] = (u64)(int64_t)-108; /* memFullErr */
            return;
        }
        if (w)
            c->x[1] = (u64)w;
        aot_call_generic(c, target);
        if (w) {
            size_t n = *np < cap ? *np : cap;
            if (!CEXC(c))
                for (size_t i = 0; i < n; i++)
                    arm[i] = (uint16_t)w[i];
            free(w);
        }
    } else if (how == 1) {
        const uint16_t *arm = (const uint16_t *)c->x[1];
        size_t n = c->x[2];
        uint32_t *w = arm && n ? calloc(n, sizeof *w) : NULL;
        if (arm && n && !w) {
            c->x[0] = (u64)(int64_t)-108;
            return;
        }
        for (size_t i = 0; w && i < n; i++)
            w[i] = arm[i];
        if (w)
            c->x[1] = (u64)w;
        aot_call_generic(c, target);
        free(w);
    } else {
        uint16_t *arm = (uint16_t *)c->x[1];
        uint32_t v = 0;
        if (arm)
            c->x[1] = (u64)&v;
        aot_call_generic(c, target);
        if (arm && !CEXC(c))
            *arm = (uint16_t)v;
    }
}

/* libffi: FFI_DEFAULT_ABI is FFI_SYSV (1) on arm64 and FFI_UNIX64 (2) on x86_64, where 1 is the first invalid one:
 * ffi_prep_cif failed with FFI_BAD_ABI and the call went through an empty cif. An ffi_closure is larger on x86_64, and
 * programs pass their own sizeof. */
typedef struct ffi_type { size_t size; u16 align, type; struct ffi_type **elements; } ffi_type;
typedef struct { /* as both sides have it, and arm64's one field more */
    u32 abi, nargs;
    ffi_type **args, *ret;
    u32 bytes, flags, nfixed /* 0: not variadic */;
} ffi_cif;
void aot_ffi_prep_cif(cpu_t *c, u64 target) {
    if (!aot_is_entry(target)) {
        if ((u32)c->x[1] == 1) c->x[1] = 2;
        ((ffi_cif *)c->x[0])->nfixed = 0;
    }
    aot_call_generic(c, target);
}
void aot_ffi_prep_cif_var(cpu_t *c, u64 target) {
    ffi_cif *f = (ffi_cif *)c->x[0];
    u32 n = (u32)c->x[2];
    aot_ffi_prep_cif(c, target);
    if (!aot_is_entry(target)) f->nfixed = n;
}
static void ffi_aty(const ffi_type *f, aty *t) {
    static const struct { u8 kind, size, sgn; } k[] = {
        {K_VOID, 0, 0}, {K_INT, 4, 1}, {K_FLOAT, 4, 0}, {K_DOUBLE, 8, 0}, {K_DOUBLE, 8, 0}, {K_INT, 1, 0}, {K_INT, 1, 1}, {K_INT, 2, 0},
        {K_INT, 2, 1}, {K_INT, 4, 0}, {K_INT, 4, 1}, {K_INT, 8, 0}, {K_INT, 8, 1}, {K_STRUCT, 0, 0}, {K_INT, 8, 0}, {K_STRUCT, 0, 0},
    };
    memset(t, 0, sizeof *t);
    if (f->type >= sizeof k / sizeof *k) { t->bad = 1; return; }
    t->kind = k[f->type].kind;
    t->size = t->align = k[f->type].size;
    t->sgn = k[f->type].sgn;
    if (t->kind != K_STRUCT) return;
    u16 off = 0;
    t->align = 1;
    for (int i = 0; f->elements && (f->type == 15 ? i < 2 : f->elements[i] != NULL); i++) { /* 15: complex, one element */
        aty e;
        ffi_aty(f->elements[f->type == 15 ? 0 : i], &e);
        t->bad |= e.bad;
        off = (u16)((off + e.align - 1) & ~(e.align - 1));
        if (e.kind == K_STRUCT)
            for (int n = 0; n < e.nleaf; n++) add_leaf(t, off + e.l[n].off, e.l[n].kind, e.l[n].size);
        else
            add_leaf(t, off, e.kind, (u8)e.size);
        off += e.size;
        if (e.align > t->align) t->align = e.align;
    }
    t->size = (u16)((off + t->align - 1) & ~(t->align - 1));
}
/* ffi_call to a translated function: x86_64's libffi would pass structs, narrow stack arguments, variadic ones and the
 * address of a struct result by its own convention, and the entry of a function doesn't know what comes. */
void aot_ffi_call(cpu_t *c, u64 target) {
    ffi_cif *f = (ffi_cif *)c->x[0];
    u64 fn = c->x[1], *ret = (u64 *)c->x[2];
    void **av = (void **)c->x[3];
    void (*own)(cpu_t *, u32);
    u32 entry;
    if (aot_is_entry(target) || !(aot_is_entry(fn) || aot_find_fn(fn, &own, &entry))) {
        aot_call_generic(c, target);
        return;
    }
    aty rt;
    ffi_aty(f->ret, &rt);
    u64 sp = c->sp, need = 0, x8 = (u64)ret;
    for (u32 i = 0; i < f->nargs; i++) need += (f->args[i]->size + 31) & ~15ull;
    if (ty_unusable(&rt) || sp - 2 * need - 1024 < c->stack_lo + 65536) {
        aot_err("m27aot: ffi_call with a signature that does not fit\n");
        abort();
    }
    u64 scratch = (sp - 128) & ~15ull;
    c->sp = (scratch - 2 * need) & ~15ull; /* the arguments, above them the copies of large structs */
    armcur a = {0, 0, c->sp};
    for (u32 i = 0; i < f->nargs; i++) {
        aty t;
        ffi_aty(f->args[i], &t);
        if (f->nfixed && i >= f->nfixed) a.ngrn = a.nsrn = 8, a.nsaa = (a.nsaa + 7) & ~7ull;
        arm_write(c, &a, &t, av[i], &scratch);
    }
    c->x[8] = x8;
    aot_icall(c, fn);
    c->sp = sp;
    if (CEXC(c) || !ret || rt.kind == K_VOID) return;
    if (rt.kind == K_INT) { /* widened to an ffi_arg */
        u64 v = 0;
        memcpy(&v, &c->x[0], rt.size);
        if (rt.sgn) v = (u64)((i64)(v << (64 - 8 * rt.size)) >> (64 - 8 * rt.size));
        *ret = v;
    } else if (rt.size <= 16 || rt.nleaf <= 4) {
        arm_get_ret(c, &rt, (u8 *)ret, x8);
    }
}
void aot_ffi_closure_alloc(cpu_t *c, u64 target) {
    if (!aot_is_entry(target)) c->x[0] += 64;
    aot_call_generic(c, target);
}

/* ---- GSS-API structs ----
 * gssapi.h has them under #pragma pack(2) on x86_64 only: gss_OID_desc {u32 length; void *elements} has its elements at
 * offset 4 there and at 8 on arm64, the OIDs of a gss_OID_set {size_t count; gss_OID elements} lie 12 or 16 bytes apart,
 * and channel bindings and gss_iov_buffer_desc {u32 type; gss_buffer_desc} are packed too (gss_buffer_desc is the same).
 * What arm code passes is replaced by a packed copy for the call (GSS copies what it keeps), and an OID or a set it gets
 * back by one it can walk. Sets on this side always have the arm layout, whoever made them, so the functions that make,
 * extend, search and free one are done here.
 * An OID the x86 library exports is packed already and comes through here too, if it isn't one of those below. The 8 bytes at offset 4 tell
 * them apart: a pointer if packed; on arm64 the padding and the low half of the pointer, which is no user address above
 * __PAGEZERO (4 GB) unless that half is below 0x8000, in the first pages of a 4 GB block. */
typedef struct { u32 len; u8 *el; } gss_oid;
typedef struct { u64 count; gss_oid *el; } gss_set;
enum { GSS_OID_IN = 1, GSS_SET_IN, GSS_OID_OUT, GSS_SET_OUT, GSS_CB_IN, GSS_IOV /* its count is the next argument */ };

/* The OIDs programs name most, in arm64's layout: an import of one is bound here instead of to the library's (link.rs), so
 * that a program can read its fields or make it the one element of a set. Their values are fixed by RFC 1964, 2743, 2744,
 * 4178 and 4121; GSS.framework exports the structs, Kerberos.framework pointers to them. */
#define GSS_NAMED(id, sym, bytes) const gss_oid gss_o_##id __asm__("___gss_" sym "_oid_desc") = {sizeof bytes - 1, (u8 *)bytes}
GSS_NAMED(krb5, "krb5_mechanism", "\x2a\x86\x48\x86\xf7\x12\x01\x02\x02");
GSS_NAMED(spnego, "spnego_mechanism", "\x2b\x06\x01\x05\x05\x02");
GSS_NAMED(ntlm, "ntlm_mechanism", "\x2b\x06\x01\x04\x01\x82\x37\x02\x02\x0a");
GSS_NAMED(iakerb, "iakerb_mechanism", "\x2b\x06\x01\x05\x02\x05");
GSS_NAMED(user, "c_nt_user_name", "\x2a\x86\x48\x86\xf7\x12\x01\x02\x01\x01");
GSS_NAMED(uid, "c_nt_machine_uid_name", "\x2a\x86\x48\x86\xf7\x12\x01\x02\x01\x02");
GSS_NAMED(struid, "c_nt_string_uid_name", "\x2a\x86\x48\x86\xf7\x12\x01\x02\x01\x03");
GSS_NAMED(host, "c_nt_hostbased_service", "\x2a\x86\x48\x86\xf7\x12\x01\x02\x01\x04");
GSS_NAMED(hostx, "c_nt_hostbased_service_x", "\x2b\x06\x01\x05\x06\x02");
GSS_NAMED(anon, "c_nt_anonymous", "\x2b\x06\x01\x05\x06\x03");
GSS_NAMED(export, "c_nt_export_name", "\x2b\x06\x01\x05\x06\x04");
GSS_NAMED(princ, "krb5_nt_principal_name", "\x2a\x86\x48\x86\xf7\x12\x01\x02\x02\x01");
static const gss_oid gss_o_princ2 = {10, (u8 *)"\x2a\x86\x48\x86\xf7\x12\x01\x02\x02\x02"}, gss_o_krb5old = {5, (u8 *)"\x2b\x05\x01\x05\x02"};
#define GSS_NAMED_PTR(id, sym) const gss_oid *gss_p_##id __asm__("_" sym)
GSS_NAMED_PTR(user, "GSS_C_NT_USER_NAME") = &gss_o_user;
GSS_NAMED_PTR(uid, "GSS_C_NT_MACHINE_UID_NAME") = &gss_o_uid;
GSS_NAMED_PTR(struid, "GSS_C_NT_STRING_UID_NAME") = &gss_o_struid;
GSS_NAMED_PTR(host, "GSS_C_NT_HOSTBASED_SERVICE") = &gss_o_host;
GSS_NAMED_PTR(hostx, "GSS_C_NT_HOSTBASED_SERVICE_X") = &gss_o_hostx;
GSS_NAMED_PTR(anon, "GSS_C_NT_ANONYMOUS") = &gss_o_anon;
GSS_NAMED_PTR(export, "GSS_C_NT_EXPORT_NAME") = &gss_o_export;
GSS_NAMED_PTR(user2, "gss_nt_user_name") = &gss_o_user;
GSS_NAMED_PTR(uid2, "gss_nt_machine_uid_name") = &gss_o_uid;
GSS_NAMED_PTR(struid2, "gss_nt_string_uid_name") = &gss_o_struid;
GSS_NAMED_PTR(host2, "gss_nt_service_name") = &gss_o_host;
GSS_NAMED_PTR(host3, "gss_nt_service_name_v2") = &gss_o_host;
GSS_NAMED_PTR(export2, "gss_nt_exported_name") = &gss_o_export;
GSS_NAMED_PTR(princ, "gss_nt_krb5_name") = &gss_o_princ;
GSS_NAMED_PTR(princ2, "gss_nt_krb5_principal") = &gss_o_princ2;
GSS_NAMED_PTR(krb5, "gss_mech_krb5") = &gss_o_krb5;
GSS_NAMED_PTR(krb5old, "gss_mech_krb5_old") = &gss_o_krb5old;

static gss_oid gss_read(const void *p) {
    u64 at4;
    gss_oid o;
    memcpy(&at4, (const u8 *)p + 4, 8);
    if (at4 >= 1ull << 32 && at4 < 1ull << 47) memcpy(&o.len, p, 4), o.el = (u8 *)at4;
    else memcpy(&o, p, sizeof o);
    return o;
}
static void gss_pack(u8 *to, gss_oid o) {
    memcpy(to, &o.len, 4);
    memcpy(to + 4, &o.el, 8);
}
static int gss_same(gss_oid a, gss_oid b) { return a.len == b.len && !memcmp(a.el, b.el, a.len); }
static int gss_append(gss_set *s, gss_oid o) {
    gss_oid *n = realloc(s->el, (s->count + 1) * sizeof *n);
    u8 *e = malloc(o.len + 1);
    if (n) s->el = n;
    if (!n || !e) { free(e); return 0; }
    memcpy(e, o.el, o.len);
    n[s->count++] = (gss_oid){o.len, e};
    return 1;
}
/* the library's OIDs are constants or interned: one copy of each, never freed */
static gss_oid *gss_intern(const u8 *p) {
    typedef struct ent { gss_oid o; struct ent *next; } ent;
    static ent *_Atomic all;
    gss_oid o = {0, NULL};
    memcpy(&o.len, p, 4);
    memcpy(&o.el, p + 4, 8);
    for (ent *e = all; e; e = e->next)
        if (gss_same(e->o, o)) return &e->o;
    ent *n = malloc(sizeof *n + o.len);
    if (!n) return NULL;
    n->o = (gss_oid){o.len, memcpy(n + 1, o.el, o.len)};
    n->next = all;
    while (!__c11_atomic_compare_exchange_weak(&all, &n->next, n, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST)) {}
    return &n->o;
}

/* args: 4 bits for each argument, GSS_OID_IN ... */
void aot_gss(cpu_t *c, u64 target, u64 args) {
    u64 *slot[16], old[16], out[16] = {0};
    void *tmp[16] = {0};
    if (aot_is_entry(target)) {
        aot_call_generic(c, target);
        return;
    }
    for (int i = 0; i < 16; i++) {
        slot[i] = i < 8 ? &c->x[i] : (u64 *)c->sp + (i - 8); /* those on the stack are all pointers, 8 bytes each */
        u32 k = args >> 4 * i & 15;
        if (!k || !(old[i] = *slot[i])) continue;
        const u8 *p = (const u8 *)old[i];
        if (k == GSS_OID_IN) {
            if ((tmp[i] = malloc(12))) gss_pack(tmp[i], gss_read(p));
        } else if (k == GSS_SET_IN) {
            const gss_set *s = (const gss_set *)p;
            u8 *t = tmp[i] = malloc(16 + 12 * s->count);
            if (!t) continue;
            u64 el = (u64)t + 16;
            memcpy(t, &s->count, 8);
            memcpy(t + 8, &el, 8);
            for (u64 n = 0; n < s->count; n++) gss_pack(t + 16 + 12 * n, s->el[n]);
        } else if (k == GSS_CB_IN) { /* {u32, buffer, u32, buffer, buffer} */
            u8 *t = tmp[i] = malloc(56);
            if (!t) continue;
            memcpy(t, p, 4);
            memcpy(t + 4, p + 8, 20);
            memcpy(t + 24, p + 32, 32);
        } else if (k == GSS_IOV) {
            u32 n = (u32)(i < 7 ? c->x[i + 1] : *(u64 *)c->sp);
            u8 *t = tmp[i] = malloc(20 * (u64)n + 1);
            for (u32 j = 0; t && j < n; j++) memcpy(t + 20 * j, p + 24 * j, 4), memcpy(t + 20 * j + 4, p + 24 * j + 8, 16);
        } else {
            *slot[i] = (u64)&out[i];
            continue;
        }
        if (tmp[i]) *slot[i] = (u64)tmp[i];
    }
    u64 sp = c->sp;
    u32 niov[16] = {0};
    for (int i = 0; i < 15; i++)
        if ((args >> 4 * i & 15) == GSS_IOV) niov[i] = (u32)*slot[i + 1];
    aot_call_generic(c, target);
    for (int i = 0; i < 16; i++) {
        u32 k = args >> 4 * i & 15;
        if (!k || !old[i]) continue;
        if (i >= 8) ((u64 *)sp)[i - 8] = old[i];
        if (k == GSS_IOV && tmp[i])
            for (u32 j = 0; j < niov[i]; j++)
                memcpy((u8 *)old[i] + 24 * j, (u8 *)tmp[i] + 20 * j, 4), memcpy((u8 *)old[i] + 24 * j + 8, (u8 *)tmp[i] + 20 * j + 4, 16);
        if (k == GSS_OID_OUT) *(u64 *)old[i] = out[i] ? (u64)gss_intern((const u8 *)out[i]) : 0;
        if (k == GSS_SET_OUT) {
            gss_set *s = NULL;
            if (out[i] && (s = calloc(1, sizeof *s))) {
                u64 n = *(u64 *)out[i];
                const u8 *e = *(const u8 **)(out[i] + 8);
                for (u64 j = 0; j < n; j++, e += 12) {
                    gss_oid o;
                    memcpy(&o.len, e, 4);
                    memcpy(&o.el, e + 4, 8);
                    gss_append(s, o);
                }
            }
            u32 (*rel)(u32 *, u64 *) = (u32 (*)(u32 *, u64 *))dlsym(RTLD_DEFAULT, "gss_release_oid_set");
            u32 minor;
            if (out[i] && rel) rel(&minor, &out[i]);
            *(gss_set **)old[i] = s;
        }
        free(tmp[i]);
    }
}

/* gss_create_empty_oid_set (0), gss_add_oid_set_member (1), gss_test_oid_set_member (2), gss_release_oid_set (3) */
void aot_gss_set(cpu_t *c, u64 target, u32 how) {
    u32 *minor = (u32 *)c->x[0], bad = 0;
    if (aot_is_entry(target)) {
        aot_call_generic(c, target);
        return;
    }
    gss_set **ps = (gss_set **)c->x[how == 0 || how == 3 ? 1 : 2], *s = how == 0 || !ps ? NULL : how == 2 ? (gss_set *)ps : *ps;
    int has = 0;
    if (how == 1 || how == 2) {
        gss_oid o = gss_read((const void *)c->x[1]);
        for (u64 i = 0; s && i < s->count; i++) has |= gss_same(s->el[i], o);
        if (how == 2) *(int *)c->x[3] = has;
        else if (!has) bad = !s || !gss_append(s, o);
    } else if (how == 0) {
        bad = !(*ps = calloc(1, sizeof **ps));
    } else if (s) {
        for (u64 i = 0; i < s->count; i++) free(s->el[i].el);
        free(s->el);
        free(s);
        *ps = NULL;
    }
    if (minor) *minor = bad ? ENOMEM : 0;
    c->x[0] = bad ? 13u << 16 : 0; /* GSS_S_FAILURE */
}

/* ---- CoreMIDI packet lists ----
 * MIDIPacket ({u64 timeStamp; u16 length; u8 data[]}, pack(4): 10 bytes before the data) is the same on both, but in a
 * MIDIPacketList the next packet starts right after the data on x86_64 and at the next 4-byte boundary on arm64
 * (MIDIPacketNext rounds the address up). A list arm code built and walks has the arm spacing, one x86 CoreMIDI
 * builds or reads has the packed one. MIDIEventList (UMP, 32-bit words) is the same on both. */
static u16 midi_len(const u8 *p) { u16 n; memcpy(&n, p + 8, 2); return n; }
static u32 midi_num(const u8 *l) { u32 n; memcpy(&n, l, 4); return n; }
static const u8 *midi_next(const u8 *p, int arm) {
    const u8 *e = p + 10 + midi_len(p);
    return arm ? (const u8 *)(((u64)e + 3) & ~(u64)3) : e;
}

/* A copy of list `l` (arm spacing if from_arm, else packed) with the other spacing, malloc'd (4-byte aligned). */
static u8 *midi_copy(const u8 *l, int from_arm) {
    u32 n = midi_num(l);
    size_t sz = 4;
    const u8 *p = l + 4;
    for (u32 i = 0; i < n; i++, p = midi_next(p, from_arm)) sz += 10 + midi_len(p) + 3;
    u8 *out = malloc(sz + 4);
    if (!out) return NULL;
    memcpy(out, l, 4);
    u8 *q = out + 4;
    p = l + 4;
    for (u32 i = 0; i < n; i++) {
        size_t k = 10 + midi_len(p);
        memcpy(q, p, k);
        q = (u8 *)midi_next(q, !from_arm);
        p = midi_next(p, from_arm);
    }
    return out;
}

/* MIDIPacketListAdd on an arm-spaced list: x86's adds to a packed list. It is given a packed copy of just the current
 * packet (or none in an empty list); what it did to that copy (data added to the packet, or packets after it) is
 * written back from cur on with the arm spacing, if the list has room for it that way. */
static void midi_add(cpu_t *c, u64 target) {
    u8 *list = (u8 *)c->x[0], *cur = (u8 *)c->x[2];
    u64 size = c->x[1], n = c->x[4];
    u32 num = midi_num(list), one = num ? 1 : 0;
    size_t cl = num ? 10 + midi_len(cur) : 0, cap = 4 + cl + 2 * (10 + n) + 256;
    u8 *x = calloc(1, cap);
    c->x[0] = 0;
    if (!x) return;
    memcpy(x, &one, 4);
    memcpy(x + 4, cur, cl);
    u8 *(*add)(u8 *, u64, u8 *, u64, u64, const u8 *) = (u8 * (*)(u8 *, u64, u8 *, u64, u64, const u8 *)) target;
    const u8 *r = add(x, cap, x + 4, c->x[3], n, (const u8 *)c->x[5]);
    u32 got = r ? midi_num(x) : 0;
    if (r && got >= one && got <= 64) {
        u8 *at[64], *ret = NULL;
        const u8 *src[64], *p = x + 4;
        int fits = 1;
        for (u32 k = 0; k < got; k++, p = midi_next(p, 0)) {
            src[k] = p;
            at[k] = k ? (u8 *)(((u64)(at[k - 1] + 10 + midi_len(src[k - 1])) + 3) & ~(u64)3) : cur;
            if (p == r) ret = at[k];
            if (at[k] + 10 + midi_len(p) > list + size) fits = 0;
        }
        if (fits && ret) {
            for (u32 k = 0; k < got; k++) memmove(at[k], src[k], 10 + midi_len(src[k]));
            num += got - one;
            memcpy(list, &num, 4);
            c->x[0] = (u64)ret;
        }
    }
    free(x);
}

/* A MIDIReadProc or MIDIReadBlock of arm code gets the list x86 CoreMIDI made: hand it an arm-spaced copy. */
typedef struct midiwrap {
    void (*proc)(const void *, void *, void *);
    void *refcon;
} midiwrap;

static void midi_read(const void *list, void *w, void *src) {
    midiwrap *m = w;
    u8 *a = list ? midi_copy(list, 0) : NULL;
    m->proc(a ? a : list, m->refcon, src);
    free(a);
}

struct midi_bdesc {
    unsigned long reserved, size;
};
typedef struct midiblk {
    void *isa;
    int flags, reserved;
    void (*invoke)(struct midiblk *, const void *, void *);
    const struct midi_bdesc *desc;
    u64 arm; /* the arm block (a heap copy) */
} midiblk;
extern void *_NSConcreteGlobalBlock[32];
void *_Block_copy(const void *);
static const struct midi_bdesc midiblk_desc = {0, sizeof(midiblk)};

static void midiblk_invoke(midiblk *b, const void *list, void *src) {
    u8 *a = list ? midi_copy(list, 0) : NULL;
    void (*inv)(u64, const void *, void *) = *(void (**)(u64, const void *, void *))(b->arm + 16); /* Block_layout.invoke */
    inv(b->arm, a ? a : list, src);
    free(a);
}

/* how: 0 MIDISend (list in x2), 1 MIDIReceived (x1), 2 MIDIPacketListAdd, 3 MIDIInputPortCreate and
 * 4 MIDIDestinationCreate (read proc x2, refcon x3), 5 MIDIInputPortCreateWithBlock and 6 MIDIDestinationCreateWithBlock
 * (read block x3). A CoreMIDI that was translated too is arm code: nothing to convert. */
void aot_midi(cpu_t *c, u64 target, u32 how) {
    if (aot_is_entry(target)) {
        aot_call_generic(c, target);
        return;
    }
    switch (how) {
    case 0:
    case 1: {
        u32 k = how == 0 ? 2 : 1;
        u8 *x = c->x[k] ? midi_copy((const u8 *)c->x[k], 1) : NULL;
        if (x) c->x[k] = (u64)x;
        aot_call_generic(c, target);
        free(x);
        return;
    }
    case 2:
        midi_add(c, target);
        return;
    case 3:
    case 4:
        if (c->x[2]) {
            midiwrap *m = malloc(sizeof *m); /* lives as long as the port, which is the life of the client */
            if (m) {
                m->proc = (void (*)(const void *, void *, void *))c->x[2];
                m->refcon = (void *)c->x[3];
                c->x[2] = (u64)midi_read;
                c->x[3] = (u64)m;
            }
        }
        aot_call_generic(c, target);
        return;
    default:
        if (c->x[3]) {
            midiblk *b = calloc(1, sizeof *b);
            if (b) {
                b->isa = _NSConcreteGlobalBlock;
                b->flags = 1 << 28; /* BLOCK_IS_GLOBAL: copies and releases leave it be */
                b->invoke = midiblk_invoke;
                b->desc = &midiblk_desc;
                b->arm = (u64)_Block_copy((const void *)c->x[3]);
                c->x[3] = (u64)b;
            }
        }
        aot_call_generic(c, target);
        return;
    }
}

/* ---- Swift extra inhabitants of a reference ----
 * Swift stores the empty cases of an Optional around a reference (K??, [T]??, String??, an enum's cases without
 * payload) as impossible pointer values. #k is k on arm64 and k << 1 on x86_64, which keeps the low bit for Objective-C
 * tagged pointers (SwiftShims System.h: no reserved low bits on arm64, one on x86_64; both start pointers at 4 GB and
 * cap the count at INT_MAX). #0 is 0 on both, so a plain T? agrees; #1 and up do not. */
#define XI_COUNT 0x7fffffffu
#define XI_LEAST 0x100000000ull

static inline u64 xi_to_x86(u64 v) { return v && v < XI_COUNT ? v << 1 : v; }
static inline u64 xi_to_arm(u64 v) { return v && v < XI_LEAST && !(v & 1) ? v >> 1 : v; }

static void xi_class_witnesses(u64 md);

/* nil of a Data? (and of a Data??) in its second word; see swiftxi.rs */
static inline u64 xi_data_to_x86(u64 v) { return v == 0xf000000000000000ull || v == 0xb000000000000000ull ? v | 0x0f00000000000000ull : v; }
static inline u64 xi_data_to_arm(u64 v) { return v == 0xff00000000000000ull || v == 0xbf00000000000000ull ? v & ~0x0f00000000000000ull : v; }

/* An async function goes back by jumping to the continuation in its context, which the caller has put there. While such a call
 * is on its way, async_back stands in that place and the real continuation waits here, found by the context's address. */
typedef struct waiting { struct waiting *next; u64 ctx, back; void (*fn)(void *, u64 *); void *arg; } waiting;
static waiting *all_waiting[256];
static pthread_mutex_t waiting_lock = PTHREAD_MUTEX_INITIALIZER;
static waiting *take_waiting(u64 ctx) { /* with the lock held */
    for (waiting **p = &all_waiting[(ctx >> 4 ^ ctx >> 12) & 255], *w; (w = *p); p = &w->next)
        if (w->ctx == ctx) {
            *p = w->next;
            return w;
        }
    return NULL;
}
__attribute__((visibility("hidden"), used)) u64 aot_async_back_c(u64 *regs, u64 ctx) {
    pthread_mutex_lock(&waiting_lock);
    waiting *w = take_waiting(ctx);
    pthread_mutex_unlock(&waiting_lock);
    if (!w) abort();
    u64 back = w->back;
    w->fn(w->arg, regs);
    free(w);
    return back;
}
#ifdef __APPLE__
#define AOT_CSYM(n) "_" #n
#else
#define AOT_CSYM(n) #n
#endif
/* swifttailcc: the context is in r14 */
__attribute__((naked)) static void async_back(void) {
    __asm__("pushq %rbp\n movq %rsp, %rbp\n subq $208, %rsp\n"
            "movq %rdi, (%rsp)\n movq %rsi, 8(%rsp)\n movq %rdx, 16(%rsp)\n movq %rcx, 24(%rsp)\n movq %r8, 32(%rsp)\n movq %r9, 40(%rsp)\n"
            "movq %rax, 48(%rsp)\n movq %r13, 56(%rsp)\n movq %r14, 192(%rsp)\n"
            "movups %xmm0, 64(%rsp)\n movups %xmm1, 80(%rsp)\n movups %xmm2, 96(%rsp)\n movups %xmm3, 112(%rsp)\n"
            "movups %xmm4, 128(%rsp)\n movups %xmm5, 144(%rsp)\n movups %xmm6, 160(%rsp)\n movups %xmm7, 176(%rsp)\n"
            "movq %rsp, %rdi\n movq %r14, %rsi\n callq " AOT_CSYM(aot_async_back_c) "\n movq %rax, %r11\n"
            "movups 64(%rsp), %xmm0\n movups 80(%rsp), %xmm1\n movups 96(%rsp), %xmm2\n movups 112(%rsp), %xmm3\n"
            "movups 128(%rsp), %xmm4\n movups 144(%rsp), %xmm5\n movups 160(%rsp), %xmm6\n movups 176(%rsp), %xmm7\n"
            "movq (%rsp), %rdi\n movq 8(%rsp), %rsi\n movq 16(%rsp), %rdx\n movq 24(%rsp), %rcx\n movq 32(%rsp), %r8\n movq 40(%rsp), %r9\n"
            "movq 48(%rsp), %rax\n movq 56(%rsp), %r13\n movq 192(%rsp), %r14\n leave\n jmpq *%r11");
}
void aot_when_back(cpu_t *c, void (*fn)(void *, u64 *), void *arg) {
    u64 *ctx = (u64 *)c->x[22];
    waiting *w = malloc(sizeof *w), *old;
    if (!w) abort();
    *w = (waiting){NULL, (u64)ctx, ctx[1], fn, arg};
    ctx[1] = (u64)async_back;
    pthread_mutex_lock(&waiting_lock);
    old = take_waiting((u64)ctx); /* of a call that never came back */
    waiting **p = &all_waiting[((u64)ctx >> 4 ^ (u64)ctx >> 12) & 255];
    w->next = *p, *p = w;
    pthread_mutex_unlock(&waiting_lock);
    free(old);
}
static void xi_back(void *how, u64 *r) {
    for (int i = 0; i < 4; i++) {
        if ((u64)how >> (8 + i) & 1) r[i] = xi_to_arm(r[i]);
        if ((u64)how >> 14 & 1) r[i] = xi_data_to_arm(r[i]);
    }
}

/* A call to a native Swift function with such a reference in argument registers (how bits 0-7) or result registers
 * (bits 8-11), known from its mangled name (swiftxi.rs). Another translated image uses the arm rule itself.
 * Bit 12: the result is the new metadata of a generic class of the program. Bit 13: a Data? is among the arguments, bit 14:
 * among the results. Bit 15: an async function, whose results come to its continuation. */
void aot_call_swiftxi(cpu_t *c, u64 target, u32 how) {
    if (aot_is_entry(target)) {
        aot_call_generic(c, target);
        return;
    }
    for (int i = 0; i < 8; i++)
        if (how >> i & 1) c->x[i] = xi_to_x86(c->x[i]);
    if (how >> 13 & 1)
        for (int i = 0; i < 8; i++) c->x[i] = xi_data_to_x86(c->x[i]);
    if (how >> 15 & 1) {
        if (how >> 8 & 0x4f) aot_when_back(c, xi_back, (void *)(u64)how);
        aot_call_generic(c, target);
        return;
    }
    aot_call_generic(c, target);
    for (int i = 0; i < 4; i++)
        if (how >> (8 + i) & 1) c->x[i] = xi_to_arm(c->x[i]);
    if (how >> 14 & 1)
        for (int i = 0; i < 4; i++) c->x[i] = xi_data_to_arm(c->x[i]);
    if (how >> 12 & 1) xi_class_witnesses(c->x[0]);
}

/* The value witnesses of a type laid out as one reference, with the arm rule. libswiftCore's builtin tables ($sBoWV a
 * native object, $sBOWV an unknown (ObjC) object, $sBbWV a bridge object) are x86 code with the x86 rule, but the
 * metadata of a translated program's own classes and single-reference structs points at them while the program's code
 * inlines the arm rule: a VA?? (struct VA { var k: K }) built there read as `some` through the x86 runtime's generic
 * path. link.rs binds those metadata to these copies instead. Copying and destroying a value is the same on both: they
 * go to the native table's own witnesses. Swift's calling convention is C's for these signatures. */
typedef struct swift_vwt {
    void *(*init_buffer)(void *, void *, const void *);
    void (*destroy)(void *, const void *);
    void *(*init_copy)(void *, void *, const void *);
    void *(*assign_copy)(void *, void *, const void *);
    void *(*init_take)(void *, void *, const void *);
    void *(*assign_take)(void *, void *, const void *);
    unsigned (*get_tag)(const void *, unsigned, const void *);
    void (*store_tag)(void *, unsigned, unsigned, const void *);
    u64 size, stride;
    u32 flags, xi_count;
} swift_vwt;
_Static_assert(sizeof(swift_vwt) == 88, "ValueWitnessTable");

/* alignment 8 (mask 7), not POD (IsNonPOD 0x10000), inline, bitwise takable */
#define XI_FLAGS 0x10007u

/* The empty case of an Optional around such a value, arm rule (the runtime's getEnumTagSinglePayloadImpl and its
 * store twin for a payload of 8 bytes with XI_COUNT extra inhabitants: more empty cases than that would take a tag
 * byte after the payload). */
static unsigned xi_arm_get_tag(const void *value, unsigned empty, const void *self) {
    if (empty > XI_COUNT && ((const u8 *)value)[8]) {
        u32 idx;
        memcpy(&idx, value, 4);
        return idx + XI_COUNT + 1;
    }
    u64 v;
    memcpy(&v, value, 8);
    return v < XI_LEAST ? (unsigned)v + 1 : 0; /* as arm64's: no check against the count */
}

static void xi_arm_store_tag(void *value, unsigned tag, unsigned empty, const void *self) {
    int extra = empty > XI_COUNT;
    if (tag <= XI_COUNT) {
        if (extra) ((u8 *)value)[8] = 0;
        if (tag == 0) return;
        u64 v = tag - 1;
        memcpy(value, &v, 8);
        return;
    }
    u64 idx = tag - 1 - XI_COUNT;
    memcpy(value, &idx, 8);
    if (extra) ((u8 *)value)[8] = 1;
}

enum { XI_BO, XI_BUNK, XI_BB, XI_N };
static const char *const xi_native_name[XI_N] = { "$sBoWV", "$sBOWV", "$sBbWV" };
static const swift_vwt *xi_native_tab[XI_N];

static const swift_vwt *xi_native(int k) {
    const swift_vwt *t = __atomic_load_n(&xi_native_tab[k], __ATOMIC_ACQUIRE);
    if (__builtin_expect(t != 0, 1)) return t;
    t = dlsym(RTLD_DEFAULT, xi_native_name[k]);
    if (!t) {
        aot_err("m27aot: %s not found, a Swift value cannot be copied\n", xi_native_name[k]);
        abort();
    }
    if (t->size != 8 || t->stride != 8 || t->flags != XI_FLAGS || t->xi_count != XI_COUNT)
        aot_err("m27aot: %s is size %llu stride %llu flags %x xi %u, the arm-rule copy says 8 8 %x %u\n", xi_native_name[k],
                (unsigned long long)t->size, (unsigned long long)t->stride, t->flags, t->xi_count, XI_FLAGS, XI_COUNT);
    __atomic_store_n(&xi_native_tab[k], t, __ATOMIC_RELEASE);
    return t;
}

#define XI_COPIES(K)                                                                                       \
    static void *K##_ib(void *d, void *s, const void *m) { return xi_native(K)->init_buffer(d, s, m); }   \
    static void K##_de(void *o, const void *m) { xi_native(K)->destroy(o, m); }                           \
    static void *K##_ic(void *d, void *s, const void *m) { return xi_native(K)->init_copy(d, s, m); }     \
    static void *K##_ac(void *d, void *s, const void *m) { return xi_native(K)->assign_copy(d, s, m); }   \
    static void *K##_it(void *d, void *s, const void *m) { return xi_native(K)->init_take(d, s, m); }     \
    static void *K##_at(void *d, void *s, const void *m) { return xi_native(K)->assign_take(d, s, m); }
XI_COPIES(XI_BO)
XI_COPIES(XI_BUNK)
XI_COPIES(XI_BB)
#define XI_VWT(K) { K##_ib, K##_de, K##_ic, K##_ac, K##_it, K##_at, xi_arm_get_tag, xi_arm_store_tag, 8, 8, XI_FLAGS, XI_COUNT }
/* named in link.rs ARM_RULE_VWT; a hidden symbol, bound to within the image only */
#pragma GCC visibility push(hidden)
const swift_vwt aot_xi_Bo = XI_VWT(XI_BO);
const swift_vwt aot_xi_BO = XI_VWT(XI_BUNK);
const swift_vwt aot_xi_Bb = XI_VWT(XI_BB);
#pragma GCC visibility pop
/* The metadata of a non-generic class names its table in the image, where link.rs redirects it. That of a generic one
 * (Box<Int>) is made at run time, with the runtime's own table: the same redirection, on the word before the metadata. */
static void xi_class_witnesses(u64 md) {
    static const swift_vwt *const arm[XI_N] = { &aot_xi_Bo, &aot_xi_BO, &aot_xi_Bb };
    if (!md) return;
    for (int k = 0; k < XI_N; k++)
        if (M64(md - 8) == (u64)xi_native(k)) M64(md - 8) = (u64)arm[k];
}

/* A C function called through a pointer that a register-by-register call would get wrong: what its bridge does for a
 * direct call. The encoding is bridge.rs pointer_enc's. */
void aot_longjmp(cpu_t *c, u32 how) __attribute__((noreturn));
void aot_pthread_stack(cpu_t *c, u64 target, u32 how);
void aot_fenv(cpu_t *c, u32 which);
static void aot_call_special(cpu_t *c, u64 target, csig_cache *cc) {
    typedef struct { u64 n[3], fn; } spec;
    spec *s = (spec *)__atomic_load_n(&cc->sig, __ATOMIC_ACQUIRE);
    if (!s) {
        char *p = (char *)cc->enc + 2;
        s = calloc(1, sizeof *s);
        for (int i = 0; i < 3; i++) {
            s->n[i] = strtoull(p, &p, 10);
            p += *p == ',';
        }
        s->fn = *p == ':' ? (u64)dlsym(RTLD_DEFAULT, p + 1) : 0;
        if (!s->fn) s->fn = target;
        __atomic_store_n(&cc->sig, (asig *)s, __ATOMIC_RELEASE);
    }
    const u64 *n = s->n;
    xva va = { 48, 304, NULL, NULL };
    switch (cc->enc[1]) {
    case 'i': aot_call_vaint(c, target, n[0]); break;
    case 'f': aot_call_fmt(c, target, n[0], n[1], n[2]); break;
    case 'p': aot_call_pairs(c, target, n[0], n[1]); break;
    case 'v': aot_call_vafmt(c, s->fn, n[0], n[1]); break;
    case 'V': /* the variadic arguments are on the arm stack, as a va_list is */
        va.ov = (void *)c->sp;
        c->x[n[0]] = (u64)&va;
        aot_call_generic(c, s->fn);
        break;
    case 'a':
        va.ov = (void *)c->x[n[0]];
        c->x[n[0]] = (u64)&va;
        aot_call_generic(c, target);
        break;
    case 'l': aot_call_valist(c, target, n[0], n[1]); break;
    case 'r': { /* the type's letter, as in Kind::RetExt */
        aot_call_generic(c, target);
        u64 r = c->x[0];
        c->x[0] = n[0] == 'c' ? (u32)(int)(signed char)r : n[0] == 's' ? (u32)(int)(short)r : n[0] == 'S' ? (u16)r : (u8)r;
        break;
    }
    case 'j': aot_longjmp(c, n[0]);
    case 't': aot_pthread_stack(c, target, n[0]); break;
    case 'I': aot_get_imp(c, target, n[0]); break;
    case 'J': aot_jit_call(c, target, n[0]); break;
    case 'm': aot_midi(c, target, n[0]); break;
    case 's': aot_ssl_cipher(c, target, n[0]); break;
    case 'g': aot_gss(c, target, n[0]); break;
    case 'G': aot_gss_set(c, target, n[0]); break;
    case 'e': aot_fenv(c, n[0]); break;
    default: aot_call_generic(c, s->fn); break; /* '@': the function arm64 has under this name */
    }
}
