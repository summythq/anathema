// See aot_swlayout.h. Three parts: the layout model (one tree per type, with both sides' rules in it), the value
// rewriter that walks it, and the reader that builds the tree from Swift metadata.
//
// Names used below: "XI" is an extra inhabitant (a bit pattern that is no valid value; an outer enum uses it for a case
// without payload). "Spare bits" are bits that are the same in every valid value; a multi-payload enum puts its tag
// there. The rules follow IRGen (GenEnum.cpp, ExtraInhabitants.cpp, GenExistential.cpp) and the runtime (Enum.cpp).
#include "aot_swlayout.h"
#include <stdlib.h>
#include <string.h>

typedef uint64_t u64;
typedef uint32_t u32;
#define XI_MAX 0x7fffffffu         // ValueWitnessFlags::MaxNumExtraInhabitants
#define LEAST_VALID 0x100000000ull // no valid pointer is below this, on either Darwin
#define NEVER 0xffffffffu
#define MAX_DEPTH 64

enum { K_LEAF, K_PROD, K_OPT, K_MULTI, K_ANY, K_BAD };
enum { X_NONE, X_REF, X_PTR, X_INT, X_HIDDEN }; // how a leaf's XIs look: reference, plain pointer, small integer
enum { SP_NONE, SP_HEAP, SP_WORD, SP_UNKNOWN };

typedef struct {
    u32 xi;                 // number of XIs
    u32 nx;                 // K_OPT: empty cases kept in the payload's XIs
    u32 xbytes;             // enum: tag bytes after the payload
    u32 ncommon, ntag;      // K_MULTI: common spare bits, and how many of them hold the tag
    u32 casebits, ntags;    // K_MULTI: log2(empty cases per tag), number of tags
    u32 provider;           // K_PROD: the field whose XIs the type offers
    u64 *common, *tagm;     // K_MULTI: masks over the payload
    u64 *spare;             // mask over the whole value
} side_t;

typedef struct { const swl_type *t; u32 off; uint8_t dependent, how; } kid_t; // dependent: on the type parameters of a generic program type; how: see rewrite_own

struct swl_type {
    uint8_t kind, xmode, reason, pinned, loadable, same, dynamic, noninline, owner_unknown, spare_unknown, wrapped, form, align;
    u32 size, first_diff;   // first_diff: the lowest XI number the two sides write differently
    u32 xoff, xbase;        // leaf: where the XIs are, and the first value (X_INT) they start at
    u32 nkids, nempty, nactive;
    kid_t *kids;            // fields, or payload cases (off 0)
    u32 *active;            // K_PROD: fields that aren't the same on both sides
    const void *md;
    side_t s[2];
};
enum { FORM_X86, FORM_ARM, FORM_MIXED }; // what the type's witnesses take from translated code: see rewrite_own
enum { PIN_NO, PIN_ARM, PIN_X86 }; // both sides read this type's own bits by one side's rules

static void *zalloc(size_t n) { void *p = calloc(1, n ? n : 1); if (!p) abort(); return p; }
static u32 words(u32 bytes) { return (bytes + 7) / 8; }
static u64 rd(const void *p, u32 n) { // the usual sizes without a call of memcpy: every look at a value comes here
    u64 v = 0;
    if (n >= 8) memcpy(&v, p, 8);
    else if (n == 1) v = *(const uint8_t *)p;
    else if (n == 4) memcpy(&v, p, 4);
    else memcpy(&v, p, n);
    return v;
}
static void wr(void *p, u64 v, u32 n) { if (n > 8) { memset((char *)p + 8, 0, n - 8); n = 8; } memcpy(p, &v, n); }
static u32 min32(u32 a, u32 b) { return a < b ? a : b; }
static u32 log2up(u32 n) { return n < 2 ? 0 : 32 - (u32)__builtin_clz(n - 1); } // bits for n different tags
static int eff(const swl_type *t, int side) { return t->pinned == PIN_ARM ? SWL_ARM : t->pinned == PIN_X86 ? SWL_X86 : side; }
static u32 xi_count(const swl_type *t, int side) { return t->s[eff(t, side)].xi; }
static const u64 *spare_of(const swl_type *t, int side) { return t->s[eff(t, side)].spare; }

// ---- bit masks over a value of `bytes` bytes ----
static void set_bits(u64 *m, u32 from, u32 to) { for (u32 b = from; b < to; b++) m[b / 64] |= 1ull << (b % 64); }
static u32 count_bits(const u64 *m, u32 n) { u32 c = 0; for (u32 i = 0; i < n; i++) c += (u32)__builtin_popcountll(m[i]); return c; }
static u64 word_at(const uint8_t *v, u32 size, u32 i) { return rd(v + 8 * i, size - 8 * i); }

static u32 gather(const uint8_t *v, u32 size, const u64 *m, int invert, u32 max) {
    u32 out = 0, n = 0;
    for (u32 i = 0; i < words(size) && n < max; i++) {
        u32 left = size - 8 * i;
        u64 k = (invert ? ~m[i] : m[i]) & (left >= 8 ? ~0ull : (1ull << (8 * left)) - 1), w = word_at(v, size, i);
        for (; k && n < max; k &= k - 1, n++) out |= (u32)((w >> __builtin_ctzll(k)) & 1) << n;
    }
    return out;
}
static void scatter(uint8_t *v, u32 size, const u64 *m, int invert, u32 val, u32 max) { // ors the bits in
    u32 n = 0;
    for (u32 i = 0; i < words(size) && n < max && n < 32; i++) {
        u32 left = size - 8 * i;
        u64 k = (invert ? ~m[i] : m[i]) & (left >= 8 ? ~0ull : (1ull << (8 * left)) - 1), w = 0;
        for (; k && n < max && n < 32; k &= k - 1, n++) if (val >> n & 1) w |= k & -k;
        if (w) wr(v + 8 * i, word_at(v, size, i) | w, min32(left, 8));
    }
}

// ---- extra inhabitants: which one is in v (-1: a valid value), and writing one ----
static u32 multi_payload_size(const swl_type *t, int s) { return t->size - t->s[s].xbytes; }
static void rotation(const side_t *s, u32 *shl, u32 *shr, u32 *mask) {
    u32 n = min32(s->ncommon, 32), d = s->ncommon - s->ntag;
    *mask = n >= 32 ? ~0u : (1u << n) - 1;
    if (!d || d >= 32) { *shl = *shr = 0; return; }
    *shl = d, *shr = n - d;
}

static int64_t xi_get(const swl_type *t, const uint8_t *v, int side) {
    int sd = eff(t, side);
    const side_t *s = &t->s[sd];
    if (!s->xi) return -1;
    switch (t->kind) {
    case K_LEAF: case K_ANY: {
        if (t->xmode == X_INT) {
            u64 x = rd(v + t->xoff, t->size - t->xoff);
            return x >= t->xbase && x - t->xbase < s->xi ? (int64_t)(x - t->xbase) : -1;
        }
        u64 x = rd(v + t->xoff, 8);
        u32 sh = t->xmode == X_REF && sd == SWL_X86;
        if (x >= LEAST_VALID || (sh && (x & 1)) || (x >> sh) >= s->xi) return -1;
        return (int64_t)(x >> sh);
    }
    case K_PROD: { const kid_t *k = &t->kids[s->provider]; return xi_get(k->t, v + k->off, sd); }
    case K_OPT: {
        int64_t k = xi_get(t->kids[0].t, v, sd);
        return k < s->nx ? -1 : k - s->nx;
    }
    case K_MULTI: {
        u32 ps = multi_payload_size(t, sd), idx;
        if (s->ncommon && !s->xbytes) {
            u32 shl, shr, mask, m = gather(v, ps, s->common, 0, 32);
            rotation(s, &shl, &shr, &mask);
            if (shl) m = ((m << shr) | (m >> shl)) & mask;
            idx = ~m & mask;
        } else {
            u32 lo = s->ncommon ? gather(v, ps, s->common, 0, 32) : 0, bits = s->ncommon + 8 * s->xbytes;
            u32 m = lo | (s->ncommon < 32 ? (u32)rd(v + ps, s->xbytes) << s->ncommon : 0);
            idx = ~m & (bits >= 32 ? ~0u : (1u << bits) - 1);
        }
        return idx < s->xi ? (int64_t)idx : -1;
    }
    }
    return -1;
}

static void xi_put(const swl_type *t, uint8_t *v, u32 k, int side) {
    int sd = eff(t, side);
    const side_t *s = &t->s[sd];
    switch (t->kind) {
    case K_LEAF: case K_ANY:
        if (t->xmode == X_INT) wr(v + t->xoff, (u64)t->xbase + k, t->size - t->xoff);
        else wr(v + t->xoff, (u64)k << (t->xmode == X_REF && sd == SWL_X86), 8);
        return;
    case K_PROD: xi_put(t->kids[s->provider].t, v + t->kids[s->provider].off, k, sd); return;
    case K_OPT: xi_put(t->kids[0].t, v, k + s->nx, sd); return;
    case K_MULTI: {
        u32 ps = multi_payload_size(t, sd), m = ~k;
        if (!t->dynamic) memset(v, 0, ps);
        if (s->ncommon && !s->xbytes) {
            u32 shl, shr, mask;
            rotation(s, &shl, &shr, &mask);
            m &= mask;
            if (shl) m = ((m >> shr) | (m << shl)) & mask;
        }
        if (s->ncommon) scatter(v, ps, s->common, 0, m, 32);
        if (s->xbytes) wr(v + ps, s->ncommon < 32 ? m >> s->ncommon : 0, s->xbytes);
        return;
    }
    }
}

// ---- enum cases ----
static void opt_put_empty(const swl_type *t, uint8_t *v, u32 c, int sd) {
    const side_t *s = &t->s[sd];
    const swl_type *p = t->kids[0].t;
    if (c < s->nx) {
        xi_put(p, v, c, sd);
        if (s->xbytes) wr(v + p->size, 0, s->xbytes);
        return;
    }
    c -= s->nx;
    u32 tag = 1;
    if (p->size < 4) tag = 1 + (c >> (8 * p->size)), c &= (1u << (8 * p->size)) - 1;
    wr(v, c, p->size);
    wr(v + p->size, tag, s->xbytes);
}

static void multi_put_empty(const swl_type *t, uint8_t *v, u32 c, int sd) {
    const side_t *s = &t->s[sd];
    u32 ps = multi_payload_size(t, sd), tag = t->nkids;
    if (s->casebits < 32) tag += c >> s->casebits, c &= (1u << s->casebits) - 1;
    memset(v, 0, ps);
    scatter(v, ps, s->tagm, 0, tag, 32);
    scatter(v, ps, s->common, 1, c, 32);
    if (s->xbytes) wr(v + ps, s->ntag < 32 ? tag >> s->ntag : 0, s->xbytes);
}

// ---- the rewriter. With write = 0 it only looks. Returns the reason it can't, 0 if the value has the same bytes on both sides
// (most have: only empty cases differ, and tags in spare bits), else DIFFERS. ----
#define DIFFERS (-1)
static int rewrite(swl_env *e, const swl_type *t, uint8_t *v, int from, int to, int write, int depth) {
    if (t->same) return 0;
    if (depth > MAX_DEPTH) return SWL_DEEP;
    int f = eff(t, from), g = eff(t, to), r, all = 0;
    const side_t *sf = &t->s[f], *sg = &t->s[g];
    switch (t->kind) {
    case K_BAD: return t->reason;
    case K_PROD:
        for (u32 i = 0; i < t->nactive; i++) {
            const kid_t *k = &t->kids[t->active[i]];
            if ((r = rewrite(e, k->t, v + k->off, from, to, write, depth + 1)) > 0) return r;
            all |= r;
        }
        return all;
    case K_OPT: {
        const swl_type *p = t->kids[0].t;
        u32 tag = sf->xbytes ? (u32)rd(v + p->size, sf->xbytes) : 0;
        int64_t c = -1;
        if (tag) c = (int64_t)sf->nx + (p->size >= 4 ? rd(v, 4) : (rd(v, p->size) | (u64)(tag - 1) << (8 * p->size)));
        else if (sf->nx) c = xi_get(p, v, f);
        if (c < 0) return rewrite(e, p, v, from, to, write, depth + 1);
        if (c >= t->nempty) return SWL_VALUE;
        if (write && (f != g)) opt_put_empty(t, v, (u32)c, g);
        return f != g ? DIFFERS : 0;
    }
    case K_MULTI: {
        u32 ps = multi_payload_size(t, f);
        u32 tag = sf->ntag ? gather(v, ps, sf->tagm, 0, 32) : 0;
        if (sf->xbytes && sf->ntag < 32) tag |= (u32)rd(v + ps, sf->xbytes) << sf->ntag;
        if (tag >= sf->ntags) return SWL_VALUE;
        if (tag >= t->nkids) {
            u32 c = gather(v, ps, sf->common, 1, 32);
            if (sf->casebits < 32) c |= (tag - t->nkids) << sf->casebits;
            if (c >= t->nempty) return SWL_VALUE;
            if (write && f != g) multi_put_empty(t, v, c, g);
            return f != g ? DIFFERS : 0;
        }
        const swl_type *p = t->kids[tag].t;
        if (!sf->ncommon && !sg->ncommon) return rewrite(e, p, v, from, to, write, depth + 1);
        // The tag sits in the payload's spare bits: take it out, rewrite the payload, put it back. The other common spare
        // bits are 0 in a valid value, but not in the undefined rest behind a small payload, so clear them for the new side.
        uint8_t small[128], *tmp = v;
        if (!write && !p->same) {
            if (ps > sizeof small) return SWL_DEEP;
            memcpy(tmp = small, v, ps);
        }
        if (tmp != v || write)
            for (u32 i = 0; i < words(ps); i++) wr(tmp + 8 * i, word_at(tmp, ps, i) & ~sf->common[i], min32(ps - 8 * i, 8));
        r = rewrite(e, p, tmp, from, to, write, depth + 1);
        if (write) {
            for (u32 i = 0; i < words(ps); i++) wr(v + 8 * i, word_at(v, ps, i) & ~sg->common[i], min32(ps - 8 * i, 8));
            scatter(v, ps, sg->tagm, 0, tag, 32);
            if (sg->xbytes) wr(v + ps, sg->ntag < 32 ? tag >> sg->ntag : 0, sg->xbytes);
        }
        return r > 0 ? r : DIFFERS;
    }
    case K_ANY: {
        const void *md = (const void *)rd(v + 24, 8);
        if ((u64)md < LEAST_VALID) return SWL_VALUE;
        const swl_type *d = swl_type_of(e, md);
        if (d->same) return 0;
        if (d->kind == K_BAD) return d->reason;
        if (d->noninline) return SWL_HEAP; // the box is shared; it can't be rewritten in place
        return rewrite(e, d, v, from, to, write, depth + 1);
    }
    }
    return 0;
}

void swl_defined(swl_env *e, const swl_type *t, const void *val, int side, uint8_t *mask) {
    const uint8_t *v = val;
    int sd = eff(t, side);
    const side_t *s = &t->s[sd];
    switch (t->kind) {
    case K_LEAF: memset(mask, 0xff, t->size); return;
    case K_PROD: for (u32 i = 0; i < t->nkids; i++) swl_defined(e, t->kids[i].t, v + t->kids[i].off, side, mask + t->kids[i].off); return;
    case K_OPT: {
        const swl_type *p = t->kids[0].t;
        memset(mask + p->size, 0xff, s->xbytes);
        if (s->xbytes && rd(v + p->size, s->xbytes)) { memset(mask, 0xff, p->size); return; }
        if (!s->nx || xi_get(p, v, sd) < 0) { swl_defined(e, p, v, side, mask); return; }
        while (p->kind == K_PROD || p->kind == K_OPT) { // only the field that holds the inhabitant
            const kid_t *k = &p->kids[p->kind == K_PROD ? p->s[eff(p, sd)].provider : 0];
            mask += k->off, p = k->t;
        }
        if (p->kind == K_MULTI) {
            const side_t *q = &p->s[eff(p, sd)];
            u32 ps = p->size - q->xbytes;
            for (u32 b = 0; b < ps; b++) mask[b] |= (uint8_t)(q->common[b / 8] >> (b % 8 * 8));
            memset(mask + ps, 0xff, q->xbytes);
        }
        else memset(mask + p->xoff, 0xff, p->xmode == X_INT ? p->size : 8);
        return;
    }
    case K_MULTI: {
        u32 ps = multi_payload_size(t, sd), tag = s->ntag ? gather(v, ps, s->tagm, 0, 32) : 0;
        if (s->xbytes && s->ntag < 32) tag |= (u32)rd(v + ps, s->xbytes) << s->ntag;
        memset(mask + ps, 0xff, s->xbytes);
        if (tag >= t->nkids) { memset(mask, 0xff, ps); return; }
        for (u32 b = 0; b < ps; b++) mask[b] |= (uint8_t)(s->common[b / 8] >> (b % 8 * 8));
        uint8_t *tmp = zalloc(ps);
        for (u32 b = 0; b < ps; b++) tmp[b] = v[b] & (uint8_t)~(s->common[b / 8] >> (b % 8 * 8));
        swl_defined(e, t->kids[tag].t, tmp, side, mask);
        free(tmp);
        return;
    }
    case K_ANY: {
        memset(mask + 24, 0xff, t->size - 24);
        const void *md = (const void *)rd(v + 24, 8);
        const swl_type *d = (u64)md >= LEAST_VALID ? swl_type_of(e, md) : NULL;
        if (d && !d->noninline && d->kind != K_BAD) swl_defined(e, d, v, side, mask);
        else memset(mask, 0xff, d && d->noninline ? 8 : 24);
        return;
    }
    }
    memset(mask, 0xff, t->size);
}

static int rewrite_own(swl_env *e, const swl_type *t, uint8_t *v, int from, int to, int write, int depth);
int swl_look(swl_env *e, const swl_type *t, const void *v, int from, int own) {
    if (t->same) return SWL_SAME;
    int r = own && t->kind == K_BAD ? t->reason : (own ? rewrite_own : rewrite)(e, t, (uint8_t *)v, from, !from, 0, 0);
    if (r > 0) __atomic_fetch_add(&e->refused[r], 1, __ATOMIC_RELAXED);
    return r > 0 ? SWL_REFUSED : r ? SWL_CONVERTED : SWL_SAME;
}
void swl_write(swl_env *e, const swl_type *t, void *v, int from, int own) { (own ? rewrite_own : rewrite)(e, t, v, from, !from, 1, 0); }
int swl_convert(swl_env *e, const swl_type *t, void *v, int from, int to) {
    if (t->same || from == to) return SWL_SAME;
    int r = swl_look(e, t, v, from, 0); // first, so that a refusal leaves the value whole
    if (r == SWL_CONVERTED) swl_write(e, t, v, from, 0);
    return r == SWL_REFUSED ? r : SWL_CONVERTED;
}
int swl_convert_copy(swl_env *e, const swl_type *t, void *dst, const void *src, int from, int to) {
    memmove(dst, src, t->size);
    return swl_convert(e, t, dst, from, to);
}

// Between x86_64 and the form in which the witnesses of a program type take a value from translated code (t->form): those of a
// generic type go by arm64 rules only where the compiler knew the field; other fields they pass on to their own witnesses.
// Compact value witnesses are the runtime's (x86_64) code: they go by a field's layout string if its type has one, which the
// arm64 compiler wrote, and call the witnesses of all others.
enum { HOW_ARM, HOW_OWN, HOW_X86 };
static u32 multi_tag(const swl_type *t, const uint8_t *v, const side_t *s);
static int rewrite_own(swl_env *e, const swl_type *t, uint8_t *v, int from, int to, int write, int depth) {
    if (t->same || t->form == FORM_X86) return 0;
    if (t->form == FORM_ARM) return rewrite(e, t, v, from, to, write, depth);
    u32 only = ~0u;
    int all = 0;
    if (t->kind == K_MULTI && (only = multi_tag(t, v, &t->s[from])) >= t->nkids) return 0; // the tag has bytes of its own here
    for (u32 i = 0; i < (t->kind == K_MULTI ? 1 : t->nactive); i++) {
        const kid_t *k = &t->kids[t->kind == K_MULTI ? only : t->active[i]];
        if (k->how == HOW_X86 || k->t->same) continue;
        int r = (k->how == HOW_OWN ? rewrite_own : rewrite)(e, k->t, v + k->off, from, to, write, depth + 1);
        if (r > 0) return r;
        all |= r;
    }
    return all;
}

// ---- what the wrapped witnesses of a program type need: a value in x86_64 form, seen as an enum ----
static void as_payload(swl_type *o, kid_t *k, const swl_type *t, u32 nempty) { // an Optional-like enum around t
    u32 nx = min32(nempty, xi_count(t, SWL_X86)), rest = nempty - nx;
    u32 tags = !rest ? 1 : t->size >= 4 ? 2 : ((rest + (1u << (8 * t->size)) - 1) >> (8 * t->size)) + 1;
    memset(o, 0, sizeof *o);
    k->t = t, k->off = 0, o->kids = k, o->nkids = 1, o->nempty = nempty, o->size = t->size;
    o->s[SWL_X86].nx = nx, o->s[SWL_X86].xbytes = tags <= 1 ? 0 : tags <= 256 ? 1 : tags <= 65536 ? 2 : 4;
}
static u32 opt_case(const swl_type *t, const uint8_t *v, int sd) { // 0: the payload, else 1 + number of the empty case
    const swl_type *p = t->kids[0].t;
    const side_t *s = &t->s[sd];
    u32 tag = s->xbytes ? (u32)rd(v + p->size, s->xbytes) : 0;
    if (tag) return 1 + s->nx + (p->size >= 4 ? (u32)rd(v, 4) : (u32)(rd(v, p->size) | (u64)(tag - 1) << (8 * p->size)));
    int64_t c = s->nx ? xi_get(p, v, sd) : -1;
    return c < 0 || c >= s->nx ? 0 : (u32)c + 1;
}
static u32 multi_tag(const swl_type *t, const uint8_t *v, const side_t *s) {
    u32 ps = t->size - s->xbytes, tag = s->ntag ? gather(v, ps, s->tagm, 0, 32) : 0;
    return s->xbytes && s->ntag < 32 ? tag | (u32)rd(v + ps, s->xbytes) << s->ntag : tag;
}
unsigned swl_get_single(const swl_type *t, const void *v, unsigned nempty) {
    swl_type o; kid_t k;
    as_payload(&o, &k, t, nempty);
    return nempty ? opt_case(&o, v, SWL_X86) : 0;
}
void swl_store_single(const swl_type *t, void *v, unsigned tag, unsigned nempty) {
    swl_type o; kid_t k;
    as_payload(&o, &k, t, nempty);
    if (tag) opt_put_empty(&o, v, tag - 1, SWL_X86);
    else if (o.s[SWL_X86].xbytes) wr((uint8_t *)v + t->size, 0, o.s[SWL_X86].xbytes);
}
unsigned swl_case(const swl_type *t, const void *v) {
    const side_t *s = &t->s[SWL_X86];
    if (t->kind == K_OPT) return opt_case(t, v, SWL_X86);
    if (t->kind != K_MULTI) return 0;
    u32 tag = multi_tag(t, v, s);
    if (tag < t->nkids) return tag;
    u32 c = gather(v, multi_payload_size(t, SWL_X86), s->common, 1, 32);
    return t->nkids + (s->casebits < 32 ? c | (tag - t->nkids) << s->casebits : c);
}
void swl_project(const swl_type *t, void *v) { // leaves the payload of the case that v is in
    const side_t *s = &t->s[SWL_X86];
    if (t->kind != K_MULTI || !s->ncommon || multi_tag(t, v, s) >= t->nkids) return;
    u32 ps = multi_payload_size(t, SWL_X86);
    for (u32 i = 0; i < words(ps); i++) wr((uint8_t *)v + 8 * i, word_at(v, ps, i) & ~s->common[i], min32(ps - 8 * i, 8));
}
void swl_inject(const swl_type *t, void *v, unsigned c) { // v holds that case's payload
    const side_t *s = &t->s[SWL_X86];
    if (t->kind == K_OPT) {
        if (c) opt_put_empty(t, v, c - 1, SWL_X86);
        else if (s->xbytes) wr((uint8_t *)v + t->kids[0].t->size, 0, s->xbytes);
    } else if (t->kind == K_MULTI) {
        if (c >= t->nkids) { multi_put_empty(t, v, c - t->nkids, SWL_X86); return; }
        u32 ps = multi_payload_size(t, SWL_X86);
        for (u32 i = 0; i < words(ps); i++) wr((uint8_t *)v + 8 * i, word_at(v, ps, i) & ~s->common[i], min32(ps - 8 * i, 8));
        scatter(v, ps, s->tagm, 0, c, 32);
        if (s->xbytes) wr((uint8_t *)v + ps, s->ntag < 32 ? c >> s->ntag : 0, s->xbytes);
    }
}
int swl_wrapped(const swl_type *t) { return t->wrapped; }

int swl_is_same(const swl_type *t) { return t->same; }
int swl_where(const swl_type *t) { return t->kind == K_BAD ? (int)t->xoff : 0; }
int swl_reason(const swl_type *t) { return t->kind == K_BAD ? t->reason : SWL_OK; }
size_t swl_size(const swl_type *t) { return t->size; }

// ---- building the model ----
static swl_type *node(int kind, u32 size) {
    swl_type *t = zalloc(sizeof *t);
    t->kind = (uint8_t)kind, t->size = size, t->loadable = 1, t->align = 1, t->first_diff = NEVER;
    for (int i = 0; i < 2; i++) t->s[i].spare = zalloc(8 * words(size));
    return t;
}
static swl_type *bad_at(int reason, u32 line) { swl_type *t = node(K_BAD, 0); t->reason = (uint8_t)reason, t->xoff = line; return t; }
#define bad(r) bad_at(r, __LINE__)

static swl_type *leaf(u32 size, int xmode, u32 xoff, u32 xbase, u32 xi, int spare) {
    swl_type *t = node(K_LEAF, size);
    t->xmode = (uint8_t)xmode, t->xoff = xoff, t->xbase = xbase, t->same = 1;
    t->s[0].xi = t->s[1].xi = xi, t->spare_unknown = spare == SP_UNKNOWN;
    if (spare == SP_HEAP || spare == SP_WORD) t->s[SWL_ARM].spare[0] = 0xf000000000000007ull, t->s[SWL_X86].spare[0] = 0xff00000000000007ull;
    if (xmode == X_REF) t->first_diff = 1; // #0 is 0 on both
    return t;
}
static swl_type *ref(int spare) { return leaf(8, X_REF, 0, 0, XI_MAX, spare); }
static swl_type *blob(u32 size) { return leaf(size, X_NONE, 0, 0, 0, SP_NONE); }
// an integer of `size` bytes whose values are 0..n-1 in the low `used` bits: a Bool, an enum without payloads
static swl_type *small_int(u32 size, u64 n, u32 used) {
    u64 all = size >= 4 ? 1ull << 32 : 1ull << (8 * size), xi = size ? all - n : 0;
    swl_type *t = leaf(size, X_INT, 0, (u32)n, xi > XI_MAX ? XI_MAX : (u32)xi, SP_NONE);
    for (int i = 0; i < 2 && size; i++) set_bits(t->s[i].spare, used, 8 * size);
    return t;
}
// a class-bound existential: the reference, then witness tables
static swl_type *class_any(u32 tables, int spare) {
    swl_type *t = leaf(8 + 8 * tables, X_REF, 0, 0, XI_MAX, spare);
    for (u32 i = 1; i <= tables; i++) t->s[SWL_ARM].spare[i] = 0xf000000000000007ull, t->s[SWL_X86].spare[i] = 0xff00000000000007ull;
    return t;
}
static swl_type *opaque_any(u32 tables) {
    swl_type *t = leaf(32 + 8 * tables, X_REF, 24, 0, XI_MAX, SP_NONE);
    t->kind = K_ANY, t->same = 0, t->loadable = 0;
    return t;
}

// program: a type of the translated program. No native code knows its layout, only its witness table, so its x86_64 side is
// ours to choose: the arm64 structure (sizes, which field offers inhabitants, tag bits), with the fields' values by x86_64
// rules. The wrapped witnesses (swl_wrapped) speak that form.
static swl_type *product(u32 size, kid_t *kids, u32 n, int program) {
    swl_type *t = node(K_PROD, size);
    t->kids = kids, t->nkids = n, t->same = 1, t->active = zalloc(n * sizeof(u32));
    for (int s = 0; s < 2; s++) {
        u64 *m = t->s[s].spare;
        set_bits(m, 0, 8 * size); // padding is spare
        for (u32 i = 0; i < n; i++) {
            const swl_type *k = kids[i].t;
            if (k->kind == K_BAD) return bad_at(k->reason, k->xoff);
            if (kids[i].off + k->size > size) return bad(SWL_WITNESS);
            const u64 *ks = spare_of(k, s);
            for (u32 b = 0; b < 8 * k->size; b++)
                if (!(ks[b / 64] >> (b % 64) & 1)) { u32 at = 8 * kids[i].off + b; m[at / 64] &= ~(1ull << (at % 64)); }
            if (xi_count(k, s) > t->s[s].xi) t->s[s].xi = xi_count(k, s), t->s[s].provider = i; // the first with the most
        }
    }
    if (program && n) {
        t->s[1].provider = t->s[0].provider, t->s[1].xi = t->s[0].xi, memcpy(t->s[1].spare, t->s[0].spare, 8 * words(size));
        if (xi_count(kids[t->s[0].provider].t, SWL_X86) < t->s[0].xi) return bad(SWL_WITNESS);
    }
    for (u32 i = 0; i < n; i++) {
        const swl_type *k = kids[i].t;
        t->loadable &= k->loadable, t->spare_unknown |= k->spare_unknown;
        if (!k->same) t->active[t->nactive++] = i, t->same = 0;
    }
    if (t->s[0].xi || t->s[1].xi) {
        const swl_type *k = kids[t->s[SWL_ARM].provider].t;
        t->first_diff = t->s[0].provider == t->s[1].provider ? k->first_diff : 0;
        t->owner_unknown = k->owner_unknown;
        if (k->xmode == X_HIDDEN) t->xmode = X_HIDDEN;
    }
    return t;
}

static swl_type *single(const swl_type *p, u32 nempty, int program) {
    if (p->kind == K_BAD) return bad_at(p->reason, p->xoff);
    u32 nx[2], xb[2];
    for (int s = 0; s < 2; s++) {
        nx[s] = min32(nempty, xi_count(p, s));
        u32 rest = nempty - nx[s], tags = !rest ? 1 : p->size >= 4 ? 2 : ((rest + (1u << (8 * p->size)) - 1) >> (8 * p->size)) + 1;
        xb[s] = tags <= 1 ? 0 : tags <= 256 ? 1 : tags <= 65536 ? 2 : 4;
    }
    if (program) {
        if (nx[1] < nx[0] || xi_count(p, 1) < xi_count(p, 0)) return bad(SWL_WITNESS);
        nx[1] = nx[0], xb[1] = xb[0];
    }
    if (xb[0] != xb[1]) return bad(SWL_SIZE);
    swl_type *t = node(K_OPT, p->size + xb[0]);
    kid_t *k = zalloc(sizeof *k);
    k->t = p, t->kids = k, t->nkids = 1, t->nempty = nempty, t->loadable = p->loadable, t->align = p->align;
    t->owner_unknown = p->owner_unknown;
    if (p->xmode == X_HIDDEN) t->xmode = X_HIDDEN;
    for (int s = 0; s < 2; s++) {
        t->s[s].nx = nx[s], t->s[s].xbytes = xb[s], t->s[s].xi = xi_count(p, s) - nx[s];
        if (xb[s]) {
            u32 rest = nempty - nx[s], tags = p->size >= 4 ? 2 : ((rest + (1u << (8 * p->size)) - 1) >> (8 * p->size)) + 1;
            set_bits(t->s[s].spare, 8 * p->size + log2up(tags), 8 * t->size);
        }
    }
    if (program) t->s[1].xi = t->s[0].xi;
    int agree = nx[0] == nx[1] && nx[0] <= p->first_diff;
    t->same = p->same && agree;
    t->first_diff = p->first_diff == NEVER ? NEVER : p->first_diff > nx[0] ? p->first_diff - nx[0] : 0;
    if (!agree && p->owner_unknown) return bad(SWL_OWNER);
    if (!t->same && nempty && p->xmode == X_HIDDEN) return bad(SWL_NO_FIELDS); // can't tell a payload from an empty case
    return t;
}

// Sets the bytes that every value of t, empty cases included, defines.
static void always_defined(const swl_type *t, uint8_t *mask) {
    if (t->kind == K_LEAF) memset(mask, 0xff, t->size);
    if (t->kind == K_PROD) for (u32 i = 0; i < t->nkids; i++) always_defined(t->kids[i].t, mask + t->kids[i].off);
    if (t->kind != K_OPT && t->kind != K_MULTI) return;
    // the empty cases of a one-word enum write the whole word; of a bigger one, maybe just one field
    uint8_t all[8], one[8];
    if (t->size > 8) return;
    memset(all, 0xff, 8);
    for (u32 i = 0; i < t->nkids; i++) {
        memset(one, 0, 8), always_defined(t->kids[i].t, one);
        for (int b = 0; b < 8; b++) all[b] &= one[b];
    }
    for (u32 b = 0; b < t->size; b++) mask[b] |= all[b];
}

// dynamic: laid out by the runtime (a payload depends on a type parameter or a resilient type): no spare bits
static swl_type *multi(kid_t *kids, u32 np, u32 nempty, int dynamic, int program) {
    u32 ps = 0, loadable = 1, same = 1, xb[2];
    for (u32 i = 0; i < np; i++) {
        const swl_type *k = kids[i].t;
        if (k->kind == K_BAD) return bad_at(k->reason, k->xoff);
        if (k->size > ps) ps = k->size;
        loadable &= k->loadable, same &= k->same;
    }
    side_t sd[2];
    memset(sd, 0, sizeof sd);
    u32 n = words(ps);
    for (int s = 0; s < 2; s++) {
        side_t *d = &sd[s];
        d->common = zalloc(8 * n), d->tagm = zalloc(8 * n);
        if (!dynamic && loadable) {
            set_bits(d->common, 0, 8 * ps);
            for (u32 i = 0; i < np; i++) {
                const swl_type *k = kids[i].t;
                if (k->spare_unknown) return bad(SWL_SPARE);
                const u64 *ks = spare_of(k, s);
                for (u32 b = 0; b < 8 * k->size; b++) if (!(ks[b / 64] >> (b % 64) & 1)) d->common[b / 64] &= ~(1ull << (b % 64));
            }
        }
        d->ncommon = count_bits(d->common, n), d->casebits = 8 * ps - d->ncommon;
        u32 etags = !nempty ? 0 : d->casebits >= 32 ? 1 : (nempty + (1u << d->casebits) - 1) >> d->casebits;
        d->ntags = np + etags;
        u32 bits = log2up(d->ntags), extra = bits > d->ncommon ? bits - d->ncommon : 0;
        xb[s] = d->xbytes = dynamic && extra > 16 ? 4 : (extra + 7) / 8;
        d->ntag = bits - extra;
        for (u32 b = 8 * ps, left = d->ntag; left; ) if (b--, d->common[b / 64] >> (b % 64) & 1) d->tagm[b / 64] |= 1ull << (b % 64), left--;
        u32 total = d->ncommon + 8 * d->xbytes;
        u64 xi = total >= 32 ? XI_MAX : (1ull << total) - d->ntags;
        d->xi = xi > XI_MAX ? XI_MAX : (u32)xi;
        d->spare = zalloc(8 * words(ps + d->xbytes));
        for (u32 i = 0; i < n; i++) d->spare[i] = d->common[i] & ~d->tagm[i];
        if (extra) set_bits(d->spare, 8 * ps + extra, 8 * (ps + d->xbytes));
    }
    if (program) { // the arm64 tag bits on both sides, if no payload uses them on x86_64
        for (u32 i = 0; i < np; i++) for (u32 b = 0; b < 8 * kids[i].t->size; b++)
            if ((sd[0].common[b / 64] >> (b % 64) & 1) && !(spare_of(kids[i].t, 1)[b / 64] >> (b % 64) & 1)) return bad(SWL_SPARE);
        sd[1] = sd[0], xb[1] = xb[0];
    }
    if (xb[0] != xb[1]) return bad(SWL_SIZE);
    swl_type *t = node(K_MULTI, ps + xb[0]);
    t->kids = kids, t->nkids = np, t->nempty = nempty, t->dynamic = (uint8_t)dynamic, t->loadable = (uint8_t)loadable;
    t->s[0] = sd[0], t->s[1] = sd[1];
    if (memcmp(sd[0].common, sd[1].common, 8 * n)) {
        t->first_diff = 0;
        if (memcmp(sd[0].tagm, sd[1].tagm, 8 * n) || nempty > 64) same = 0;
        for (u32 c = 0; c < nempty && same; c++) {
            uint8_t *a = zalloc(2 * t->size), *b = a + t->size;
            multi_put_empty(t, a, c, 0), multi_put_empty(t, b, c, 1);
            same = !memcmp(a, b, t->size);
            free(a);
        }
        // Where a payload leaves bytes undefined, garbage may sit in bits that only the other side takes for spare.
        for (u32 i = 0; i < np && same; i++) {
            uint8_t *m = zalloc(8 * n);
            always_defined(kids[i].t, m);
            for (u32 b = 0; b < ps; b++) if (((sd[0].common[b / 8] ^ sd[1].common[b / 8]) >> (b % 8 * 8) & 0xff) && !m[b]) same = 0;
            free(m);
        }
    }
    t->same = (uint8_t)same;
    return t;
}

// The type's owner decides whose rules its own bits follow, and the type's witness table confirms it: `witness_rule`
// says which side's inhabitants the table writes (-1: neither).
static int witness_rule(swl_env *e, const swl_type *t, const void *md);

static int has_string(const void *md);
static swl_type *own(swl_env *e, swl_type *t, const void *md, int owner, int generic) {
    if (t->kind == K_BAD) {
        if (owner != SWL_RESILIENT) return t;
        t = blob(0), t->xmode = X_HIDDEN; // native code's business; the caller sets the size
    }
    if (owner == SWL_RESILIENT) {
        t->pinned = PIN_X86, t->same = 1, t->first_diff = NEVER, t->owner_unknown = 0;
        return t;
    }
    if (owner == SWL_UNKNOWN) {
        if (!t->same) return bad(SWL_OWNER);
        t->owner_unknown = t->first_diff != NEVER;
        return t;
    }
    // Witnesses the arm64 compiler wrote follow arm64 rules. Those of a generic type ask their arguments' witnesses, and
    // those of a generic class are the runtime's own, so they follow whatever their contents do.
    // A non-generic type's witnesses copy and destroy by arm64 rules even where those about enum cases ask the runtime (a
    // struct { NSObject?? } does): wrapped, the latter are answered here, so only the former count.
    if (e->wrap && owner == SWL_PROGRAM && generic && !t->same) {
        u32 arm = 0, x86 = 0, mixed = 0, known = 0, string = (u32)has_string(md); // fields that need converting, by the form in which the witnesses take them
        for (u32 i = 0; i < t->nkids; i++) {
            kid_t *k = &t->kids[i];
            if (k->t->same) continue;
            known |= !k->dependent;
            k->how = string ? (has_string(k->t->md) ? HOW_OWN : HOW_X86) : k->dependent ? HOW_OWN : HOW_ARM;
            *(k->how == HOW_X86 || (k->how == HOW_OWN && k->t->form == FORM_X86) ? &x86 : k->how == HOW_ARM || k->t->form == FORM_ARM ? &arm : &mixed) += 1;
        }
        // The witnesses about inhabitants are always the program's, which go by arm64 rules for the fields the compiler knew.
        if (arm || mixed || (string && known)) {
            int apart = t->kind == K_PROD || (t->kind == K_MULTI && !t->s[0].ncommon && !t->s[1].ncommon); // no tag inside the payload
            if ((!apart && (x86 || mixed || string)) || (e->can_wrap && !e->can_wrap(md))) return bad(SWL_MIXED);
            t->form = !arm && !mixed ? FORM_X86 : apart ? FORM_MIXED : FORM_ARM, t->wrapped = 1;
        }
        return t;
    }
    // native code, which asks the witnesses of what is inside: wrapped, those all answer by x86_64 rules (not in a trial)
    if (e->wrap && owner != SWL_PROGRAM) return t;
    int rule = e->wrap && owner == SWL_PROGRAM && !generic && !t->same ? SWL_ARM : t->first_diff != NEVER ? witness_rule(e, t, md) : owner == SWL_PROGRAM && !generic ? SWL_ARM : SWL_X86;
    if (rule < 0 || (owner != SWL_PROGRAM && rule != SWL_X86)) return bad(SWL_WITNESS);
    if (owner != SWL_PROGRAM) return t;
    if (rule == SWL_ARM) {
        if (!e->wrap) t->same = 1;
        else if (t->kind == K_OPT) t->same = t->kids[0].t->same;
        else if (t->kind == K_MULTI) { t->same = 1; for (u32 i = 0; i < t->nkids; i++) t->same &= t->kids[i].t->same; }
        if (t->same) t->pinned = PIN_ARM, t->first_diff = NEVER; // the program's witnesses serve native code as they are
        else if (generic || (e->can_wrap && !e->can_wrap(md))) return bad(SWL_MIXED);
        else t->form = FORM_ARM, t->wrapped = 1;
    }
    return t;
}

// ---- Swift metadata (include/swift/ABI/Metadata.h). Every read goes through these. ----
enum { MD_STRUCT = 0x200, MD_ENUM, MD_OPTIONAL, MD_FOREIGN_CLASS, MD_OPAQUE = 0x300, MD_TUPLE, MD_FUNCTION, MD_EXISTENTIAL,
       MD_METATYPE, MD_OBJC_CLASS, MD_EXISTENTIAL_METATYPE };
typedef const uint8_t *ptr;
static ptr at_ptr(const void *p, long off) { ptr v; memcpy(&v, (ptr)p + off, 8); return v; }
static u32 at_u32(const void *p, long off) { u32 v; memcpy(&v, (ptr)p + off, 4); return v; }
static uint16_t at_u16(const void *p, long off) { uint16_t v; memcpy(&v, (ptr)p + off, 2); return v; }
static ptr at_rel(const void *p, long off) { int32_t d; memcpy(&d, (ptr)p + off, 4); return d ? (ptr)p + off + d : NULL; }
typedef struct { u64 size, stride; u32 flags, xi; } vwt_t; // the data half of a value witness table
static vwt_t witness(const void *md) { vwt_t w; memcpy(&w, at_ptr(md, -8) + 64, sizeof w); return w; }
static int has_string(const void *md) { // a layout string: TypeContextDescriptorFlags::HasLayoutString
    return md && ((u64)at_ptr(md, 0) == MD_STRUCT || (u64)at_ptr(md, 0) == MD_ENUM) && at_u32(at_ptr(md, 8), 0) >> 20 & 1;
}

#define VW_NONPOD 0x10000u
#define VW_NONINLINE 0x20000u

// The types being built, innermost first. A type can only meet itself again behind a pointer (an indirect case, a type
// argument), where all that matters is whether it needs converting: assume not, and check at the end.
typedef struct frame { const void *md; struct frame *up; int depth, assumed; } frame;
static const swl_type *type_of(swl_env *e, const void *md, frame *f);

static int witness_rule(swl_env *e, const swl_type *t, const void *md) {
    typedef void store_t(void *v, u32 which, u32 empties, const void *md);
    store_t *store;
    ptr table = at_ptr(md, -8);
    memcpy(&store, table + 56, 8); // storeEnumTagSinglePayload
    u32 k = t->first_diff, rule = 3;
    if (k >= xi_count(t, 0) || k >= xi_count(t, 1)) return SWL_X86; // no two rules to tell apart
    uint8_t *b = zalloc(3 * (t->size + 16));
    uint8_t *want[2] = {b + t->size + 16, b + 2 * (t->size + 16)};
    if (e->trial) e->trial(1);
    store(b, k + 1, k + 1, md);
    if (e->trial) e->trial(0);
    for (int side = 0; side < 2; side++) {
        xi_put(t, want[side], k, side);
        if (memcmp(b, want[side], t->size)) rule &= ~(1u << side);
    }
    free(b);
    return rule & 2 ? SWL_X86 : rule & 1 ? SWL_ARM : -1;
}

static size_t name_len(ptr s) { // a mangled name may hold references, whose bytes may be 0
    ptr p = s;
    while (*p) p += *p <= 0x17 ? 5 : *p <= 0x1f ? 9 : 1;
    return (size_t)(p - s);
}

// Stored directly, the metatype of anything but a class takes no room, while its metadata says 8 bytes (generic code
// stores it that way). 1: md is such a metatype, 2: a tuple with one in it, whose metadata has the wrong offsets.
static int thin_metatypes(const void *md, int depth) {
    u64 kind = (u64)at_ptr(md, 0);
    if (kind == MD_METATYPE) {
        u64 k = (u64)at_ptr(at_ptr(md, 8), 0);
        return k >= MD_STRUCT && k <= 0x7ff && k != MD_FOREIGN_CLASS && k != MD_OBJC_CLASS;
    }
    if (kind == MD_TUPLE && depth < 16)
        for (u32 i = 0, n = at_u32(md, 8); i < n; i++) if (thin_metatypes(at_ptr(md, 24 + 16 * i), depth + 1)) return 2;
    return 0;
}

// *bare: the field's type is a type parameter itself
static const swl_type *field_type(swl_env *e, ptr name, const void *desc, const void *const *args, frame *f, int *bare) {
    size_t n = name_len(name);
    if (bare) *bare = n && (name[0] == 'x' || name[0] == 'q');
    if (n > 2 && name[n - 2] == 'X' && strchr("wou", name[n - 1])) { // weak, unowned, unowned(unsafe)
        int form = name[n - 1];
        const void *md = e->type_by_name ? e->type_by_name((const char *)name, n - 2, desc, args) : NULL;
        if (!md) return bad(SWL_NO_TYPE);
        const swl_type *r = type_of(e, md, f);
        if (r->kind == K_BAD) return r;
        int optional = at_ptr(md, 0) == (ptr)MD_OPTIONAL;
        if (form == 'u') { // a plain reference
            const swl_type *c = optional ? r->kids[0].t : r;
            if (c->kind != K_LEAF || c->xmode != X_REF || c->size != 8) return bad(SWL_KIND);
            swl_type *u = ref(SP_HEAP);
            return optional ? single(u, 1, 0) : u;
        }
        // weak and unowned: null is the only pattern that is no value, and an Optional has used it
        swl_type *t = leaf(r->size, X_PTR, 0, 0, !optional, r->size > 8 ? SP_UNKNOWN : SP_NONE);
        const swl_type *c = optional ? r->kids[0].t : r;
        t->loadable = form == 'o' && c->kind == K_LEAF && c->s[0].spare[0] != 0; // unowned, to a Swift class
        return t;
    }
    if (n >= 2 && name[0] == 'B') {
        char c = (char)name[1];
        u32 bits = 0;
        for (size_t i = 2; i < n && name[i] >= '0' && name[i] <= '9'; i++) bits = 10 * bits + (name[i] - '0');
        if (c == 'i' && bits) { // iN: N bits in the next power of two of bytes
            u32 size = 1;
            while (8 * size < bits) size *= 2;
            if (bits == 1) return small_int(1, 2, 1);
            if (8 * size == bits) return blob(size);
            swl_type *t = leaf(size, X_HIDDEN, 0, 0, 0, SP_NONE);
            for (int s = 0; s < 2; s++) set_bits(t->s[s].spare, bits, 8 * size);
            return t;
        }
        if (c == 'f' && bits) return blob(bits == 80 ? 16 : bits / 8);
        if (c == 'w' && n == 2) return blob(8);
        if (c == 'p' && n == 2) return leaf(8, X_PTR, 0, 0, 1, SP_NONE);
        if (c == 'o' && n == 2) return ref(SP_HEAP);
        if ((c == 'O' || c == 'b') && n == 2) return ref(SP_NONE);
    }
    const void *md = e->type_by_name ? e->type_by_name((const char *)name, n, desc, args) : NULL;
    if (!md) return bad(SWL_NO_TYPE);
    int thin = thin_metatypes(md, 0);
    if (thin) return thin == 1 ? blob(0) : bad(SWL_KIND);
    return type_of(e, md, f);
}

// Does a field's type mention its context's type parameters? Without arguments the runtime can't name such a type.
static int dependent(swl_env *e, ptr name, const void *desc) {
    return !e->type_by_name((const char *)name, name_len(name), desc, NULL);
}

static int has_type(const swl_type *t, const void *md, int depth) {
    if (t->md == md) return 1;
    for (u32 i = 0; depth < 16 && i < t->nkids; i++) if (has_type(t->kids[i].t, md, depth + 1)) return 1;
    return 0;
}

// A type argument that needs converting but isn't stored inline is behind a pointer (Array<T>, a generic class).
// With wrap that is no reason to refuse: what is behind a pointer stays in the form of the side that made it (SwiftUI's own
// storage behind a State is x86_64, an array of the program arm64), and the value itself is better converted than not.
static int args_hidden(swl_env *e, const void *desc, u32 fixed, const void *const *args, const swl_type *t, frame *f) {
    if (e->wrap) return 0;
    ptr g = (ptr)desc + fixed + 8, kinds = g + 8;
    u32 np = at_u16(g, 0), nreq = at_u16(g, 2), packs = at_u16(g, 6) & 1, shapes = 0, pack = 0;
    ptr shape = kinds + ((np + 3) & ~3u) + 12 * nreq;
    if (packs) shapes = at_u16(shape, 2);
    const void *const *a = args + shapes;
    for (u32 i = 0; i < np; i++) {
        if (!(kinds[i] & 0x80)) continue;
        u32 kind = kinds[i] & 0x3f, count = 1;
        const void *const *list = a++;
        if (kind == 2) continue; // an integer
        if (kind == 1) {
            if (!packs) return 1;
            count = (u32)(uintptr_t)args[at_u16(shape, 4 + 8 * pack++ + 4)];
            list = (const void *const *)((uintptr_t)*list & ~(uintptr_t)1);
        } else if (kind) return 1;
        for (u32 j = 0; j < count; j++) {
            const swl_type *at = type_of(e, list[j], f);
            if (!at->same && at->kind != K_ANY && !(t && has_type(t, list[j], 0))) return 1;
        }
    }
    return 0;
}

static int c_struct(const void *desc) {
    ptr parent = at_rel(desc, 4); // an indirect reference has its low bit set
    if ((uintptr_t)parent & 1) parent = at_ptr(parent - 1, 0);
    ptr mod = parent && (at_u32(parent, 0) & 31) == 0 ? at_rel(parent, 8) : NULL;
    return mod && !strcmp((const char *)mod, "__C");
}

static const swl_type *nominal(swl_env *e, const void *md, u64 kind, frame *f) {
    const void *desc = at_ptr(md, 8);
    vwt_t w = witness(md);
    const void *const *args = (const void *const *)((ptr)md + 16);
    int owner = e->owner ? e->owner(desc, md) : SWL_FROZEN;
    int generic = (at_u32(desc, 0) & 0x80) != 0, program = e->wrap && owner == SWL_PROGRAM && !generic, ours = e->wrap && owner == SWL_PROGRAM && generic;
    swl_type *t = NULL;
    ptr fd = at_rel(desc, 16);
    if (kind == MD_OPTIONAL) {
        t = single(type_of(e, args[0], f), 1, 0), program = 0, owner = SWL_FROZEN;
    } else if (w.size < 8 && !fd) { // too small for a reference: same bytes on both sides
        t = blob((u32)w.size), t->xmode = X_HIDDEN, t->s[0].xi = t->s[1].xi = w.xi;
    } else if (!fd && !(kind == MD_ENUM && !(at_u32(desc, 20) & 0xffffff))) {
        t = bad(SWL_NO_FIELDS);
    } else if (kind == MD_STRUCT) {
        u32 n = at_u32(desc, 20), vec = at_u32(desc, 24);
        if (!w.xi && c_struct(desc)) { // a C struct: no Swift enums inside, no spare bits
            t = blob((u32)w.size);
        } else {
            kid_t *k = zalloc(n * sizeof *k);
            u32 rec = at_u16(fd, 10);
            if (n && !vec) t = bad(SWL_NO_FIELDS);
            for (u32 i = 0; i < n && !t; i++) {
                ptr nm = at_rel(fd, 16 + rec * i + 4);
                k[i].off = at_u32(md, 8 * vec + 4 * i);
                k[i].t = nm ? field_type(e, nm, desc, args, f, NULL) : bad(SWL_NO_FIELDS);
            }
            for (u32 i = 0; i < n && !t && ours; i++) if (!k[i].t->same) k[i].dependent = (uint8_t)dependent(e, at_rel(fd, 16 + rec * i + 4), desc);
            if (!t) t = product((u32)w.size, k, n, program);
        }
    } else {
        u32 np = at_u32(desc, 20) & 0xffffff, dynamic = at_u32(desc, 20) >> 24, ne = at_u32(desc, 24);
        u32 rec = fd ? at_u16(fd, 10) : 0, total = np + ne, unsure = 0;
        kid_t *k = zalloc(np * sizeof *k);
        for (u32 i = 0; i < np; i++) {
            int bare = 0;
            ptr nm = at_rel(fd, 16 + rec * i + 4);
            if (at_u32(fd, 16 + rec * i) & 1) { k[i].t = ref(SP_HEAP); continue; } // an indirect case: a box
            k[i].t = nm ? field_type(e, nm, desc, args, f, &bare) : bad(SWL_NO_FIELDS);
            // In a generic enum laid out at compile time a parameter's own spare bits aren't used.
            if ((at_u32(desc, 0) & 0x80) && !dynamic && np > 1 && k[i].t->kind != K_BAD) {
                if (bare) k[i].t = ref(SP_NONE);
                else if (!(k[i].t->kind == K_LEAF && k[i].t->xmode == X_REF)) unsure = 1;
            }
        }
        // an indirect box of a type that needs converting can't be reached; the box is opaque to us, so refuse
        // (with wrap it stays in the form of the side that made it, as everything behind a pointer does)
        for (u32 i = 0; i < np && !t && !e->wrap; i++) {
            ptr nm = at_rel(fd, 16 + rec * i + 4);
            if (!(at_u32(fd, 16 + rec * i) & 1) || !nm) continue;
            const void *in = e->type_by_name ? e->type_by_name((const char *)nm, name_len(nm), desc, args) : NULL;
            if (!in) t = bad(SWL_NO_TYPE);
            else if (!type_of(e, in, f)->same) t = bad(SWL_HEAP);
        }
        for (u32 i = 0; i < np && !t && ours; i++)
            if (!k[i].t->same && !(at_u32(fd, 16 + rec * i) & 1)) k[i].dependent = (uint8_t)dependent(e, at_rel(fd, 16 + rec * i + 4), desc);
        if (t) ;
        else if (unsure) t = bad(SWL_SPARE);
        else if (np > 1) t = multi(k, np, ne, dynamic != 0, program);
        else if (np == 1) t = ne ? single(k[0].t, ne, program) : product((u32)w.size, k, 1, program);
        else if (!w.xi && w.size) t = blob((u32)w.size); // a C enum: any integer may turn up
        else t = small_int((u32)w.size, total, total > 1 ? log2up(total) : 0);
    }
    if (kind != MD_OPTIONAL && (at_u32(desc, 0) & 0x80) && (w.flags & VW_NONPOD) && t->kind != K_BAD && owner != SWL_RESILIENT)
        if (args_hidden(e, desc, 28, args, t, f)) t = bad(SWL_HEAP);
    t = own(e, t, md, owner, generic);
    if (t->xmode == X_HIDDEN && t->kind == K_LEAF) {
        swl_type *b = blob((u32)w.size);
        b->xmode = X_HIDDEN, b->s[0].xi = b->s[1].xi = w.xi, b->pinned = t->pinned;
        t = b;
    }
    return t;
}

static swl_type *class_ref(swl_env *e, const void *md, frame *f) {
    u32 isswift = (u32)(uintptr_t)at_ptr(md, 32) & 3;
    if (!isswift) return ref(SP_NONE);
    const void *desc = at_ptr(md, 64);
    if (!desc) return ref(SP_HEAP); // an artificial subclass (KVO)
    u32 fl = at_u32(desc, 0);
    if (fl & 0x80) {
        long off; // of the class's own members, which start with its type arguments
        if (fl >> 16 & (1u << 13)) { ptr b = at_rel(desc, 24); off = b ? (long)rd(b, 8) : 0; }
        else off = 8 * (fl >> 16 & (1u << 12) ? -(long)at_u32(desc, 24) : (long)at_u32(desc, 28) - (long)at_u32(desc, 32));
        if (!off || args_hidden(e, desc, 44, (const void *const *)((ptr)md + off), NULL, f)) return bad(SWL_HEAP);
    }
    int owner = e->owner ? e->owner(desc, md) : SWL_FROZEN;
    return own(e, ref(SP_HEAP), md, owner == SWL_PROGRAM ? SWL_PROGRAM : SWL_FROZEN, 0); // a reference's layout is never hidden
}

static const swl_type *build(swl_env *e, const void *md, frame *f) {
    u64 kind = (u64)at_ptr(md, 0);
    if (kind > 0x7ff || !kind) return class_ref(e, md, f);
    u32 fl;
    switch (kind) {
    case MD_STRUCT: case MD_ENUM: case MD_OPTIONAL: return nominal(e, md, kind, f);
    case MD_FOREIGN_CLASS: case MD_OBJC_CLASS: { // a C or Objective-C class; its metadata, and so its witnesses, may be the program's
        swl_type *t = ref(SP_NONE);
        if (e->wrap && witness_rule(e, t, md) == SWL_ARM) t->pinned = PIN_ARM, t->first_diff = NEVER;
        return t;
    }
    case MD_TUPLE: {
        u32 n = at_u32(md, 8);
        kid_t *k = zalloc(n * sizeof *k);
        for (u32 i = 0; i < n; i++) k[i].t = type_of(e, at_ptr(md, 24 + 16 * i), f), k[i].off = at_u32(md, 32 + 16 * i);
        return product((u32)witness(md).size, k, n, 0);
    }
    case MD_FUNCTION:
        fl = at_u32(md, 8) >> 16 & 0xff;
        if (fl == 1) return ref(SP_HEAP); // a block
        return leaf(fl ? 8 : 16, X_PTR, 0, 0, XI_MAX, SP_NONE);
    case MD_EXISTENTIAL:
        fl = at_u32(md, 8);
        if ((fl >> 24 & 0x3f) == 1) return ref(SP_HEAP); // any Error, a box
        if (fl & 0x80000000u) return opaque_any(fl & 0xffffff);
        if (fl & 0x40000000u) { // of a class: like that class, if it counts references Swift's way
            ptr sup = at_ptr(md, 16);
            int native = (u64)at_ptr(sup, 0) > 0x7ff && ((uintptr_t)at_ptr(sup, 32) & 3) && (at_u32(sup, 40) & 2);
            return class_any(fl & 0xffffff, native ? SP_HEAP : SP_NONE);
        }
        return class_any(fl & 0xffffff, SP_NONE);
    case MD_METATYPE: return ref(SP_HEAP); // a metadata pointer follows a heap reference's rules
    case MD_EXISTENTIAL_METATYPE: return class_any(at_u32(md, 16) & 0xffffff, SP_HEAP);
    case MD_OPAQUE:
        if (md == e->native_object) return ref(SP_HEAP);
        if (md == e->unknown_object || md == e->bridge_object) return ref(SP_NONE);
        if (md == e->raw_pointer) return leaf(8, X_PTR, 0, 0, 1, SP_NONE);
        if (!witness(md).xi && !(witness(md).flags & VW_NONPOD)) return blob((u32)witness(md).size); // integers, floats
    }
    return bad(SWL_KIND);
}

// The cache: open addressing, filled once per type, never emptied (metadata lives as long as the process).
#define CACHE_BITS 14
static struct { const void *md; const swl_type *t; } cache[1 << CACHE_BITS];
static u32 slot_of(const void *md) { return (u32)(((uintptr_t)md >> 3) * 0x9e3779b97f4a7c15ull >> (64 - CACHE_BITS)); }

static const swl_type *cache_find(const void *md) {
    for (u32 i = slot_of(md), n = 0; n < 32; n++, i = (i + 1) & ((1 << CACHE_BITS) - 1)) {
        const void *k = __atomic_load_n(&cache[i].md, __ATOMIC_ACQUIRE);
        if (k == md) return __atomic_load_n(&cache[i].t, __ATOMIC_ACQUIRE); // NULL while another thread fills it
        if (!k) return NULL;
    }
    return NULL;
}
static void cache_add(const void *md, const swl_type *t) {
    for (u32 i = slot_of(md), n = 0; n < 32; n++, i = (i + 1) & ((1 << CACHE_BITS) - 1)) {
        const void *k = NULL;
        if (__atomic_compare_exchange_n(&cache[i].md, &k, md, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE) || k == md) {
            __atomic_store_n(&cache[i].t, t, __ATOMIC_RELEASE);
            return;
        }
    }
}

static const swl_type *type_of(swl_env *e, const void *md, frame *up) {
    const swl_type *t = cache_find(md);
    if (t) return t;
    frame f = {md, up, up ? up->depth + 1 : 0, 0};
    if (f.depth > MAX_DEPTH) return bad(SWL_DEEP);
    for (frame *p = up; p; p = p->up) if (p->md == md) {
        for (frame *q = up; q != p->up; q = q->up) q->assumed |= q == p ? 2 : 1;
        return blob(0);
    }
    swl_type *n = (swl_type *)build(e, md, &f);
    // an Objective-C class as such, not wrapped in Swift metadata, has no witness table
    int bare = (u64)at_ptr(md, 0) > 0x7ff && !((uintptr_t)at_ptr(md, 32) & 3);
    vwt_t w = bare ? (vwt_t){8, 8, VW_NONPOD, xi_count(n, SWL_X86)} : witness(md);
    if (n->kind != K_BAD && (n->size != w.size || (n->xmode != X_HIDDEN && xi_count(n, SWL_X86) != w.xi))) { if (e->odd) e->odd(md, n); n = bad(SWL_WITNESS); }
    // C code laid out a C struct, the same way on both sides, and its unions and bit fields aren't among its Swift fields.
    if (n->kind == K_BAD && (u64)at_ptr(md, 0) == MD_STRUCT && !(w.flags & VW_NONPOD) && c_struct(at_ptr(md, 8)))
        n = blob((u32)w.size), n->xmode = X_HIDDEN, n->s[0].xi = n->s[1].xi = w.xi;
    if (n->kind != K_BAD && (f.assumed & 2) && !n->same) n = bad(SWL_HEAP); // the assumption was wrong
    if (n->kind == K_BAD) n->size = (u32)w.size;
    if (!n->md) n->md = md;
    n->noninline = (w.flags & VW_NONINLINE) != 0;
    if (f.assumed & 1) return n; // rests on a type that isn't finished: build it again when asked for by itself
    if (n->kind == K_BAD) __atomic_fetch_add(&e->refused[n->reason], 1, __ATOMIC_RELAXED);
    cache_add(md, n);
    return n;
}
const swl_type *swl_type_of(swl_env *e, const void *md) { return type_of(e, md, NULL); }

// ---- text form, for the recorded tests ----
// (i N) blob, (n SIZE COUNT) small integer, (h) native reference, (r) reference without spare bits, (p SIZE XI) pointer,
// (c TABLES) class-bound existential, (t TABLES) existential metatype, (a TABLES) opaque existential, (s SIZE OFF T ...) product, (o EMPTY T), (m EMPTY T ...),
// (d EMPTY T ...) multi-payload laid out by the runtime, (x) refused, (? SIZE) unknown inhabitants, (u SIZE XI) weak/unowned
static void put(char **o, char *end, const char *fmt, u64 v) {
    for (; *fmt; fmt++) {
        char d[24];
        int n = 0;
        if (*fmt != '%') { if (*o < end) *(*o)++ = *fmt; continue; }
        do d[n++] = (char)('0' + v % 10); while (v /= 10);
        while (n--) if (*o < end) *(*o)++ = d[n];
    }
}
static void print(const swl_type *t, char **o, char *end) {
    switch (t->kind) {
    case K_BAD: put(o, end, "(x %)", t->reason); return;
    case K_ANY: put(o, end, "(a %)", (t->size - 32) / 8); return;
    case K_LEAF:
        if (t->xmode == X_HIDDEN) put(o, end, "(? %)", t->size);
        else if (t->xmode == X_NONE) put(o, end, "(i %)", t->size);
        else if (t->xmode == X_INT) put(o, end, "(n %", t->size), put(o, end, " %)", t->xbase);
        else if (t->xmode == X_PTR && t->s[0].xi < 2 && !t->loadable) put(o, end, "(u %", t->size), put(o, end, " %)", t->s[0].xi);
        else if (t->xmode == X_PTR) put(o, end, "(p %", t->size), put(o, end, " %)", t->s[0].xi);
        else if (t->size > 8) put(o, end, t->s[0].spare[0] ? "(t %)" : "(c %)", (t->size - 8) / 8);
        else put(o, end, t->s[0].spare[0] ? "(h)" : "(r)", 0);
        return;
    case K_PROD: put(o, end, "(s %", t->size); break;
    case K_OPT: put(o, end, "(o %", t->nempty); break;
    case K_MULTI: put(o, end, t->dynamic ? "(d %" : "(m %", t->nempty); break;
    }
    for (u32 i = 0; i < t->nkids; i++) {
        if (t->kind == K_PROD) put(o, end, " %", t->kids[i].off);
        put(o, end, " ", 0), print(t->kids[i].t, o, end);
    }
    put(o, end, ")", 0);
}
size_t swl_print(const swl_type *t, char *out, size_t cap) {
    char *o = out;
    print(t, &o, out + cap - 1);
    *o = 0;
    return (size_t)(o - out);
}

static u32 num(const char **s) { while (**s == ' ') ++*s; return (u32)strtoul(*s, (char **)s, 10); }
const swl_type *swl_parse(swl_env *e, const char **s) {
    while (**s == ' ') ++*s;
    if (*(*s)++ != '(') return bad(SWL_KIND);
    char c = *(*s)++;
    u32 a = 0, b = 0, n = 0;
    if (!strchr("hr", c)) a = num(s);
    if (strchr("npu", c)) b = num(s);
    kid_t *k = zalloc(256 * sizeof *k);
    while (**s == ' ' && n < 256) {
        if (c == 's') k[n].off = num(s);
        k[n++].t = swl_parse(e, s);
    }
    if (*(*s)++ != ')') return bad(SWL_KIND);
    switch (c) {
    case 'i': return blob(a);
    case 'n': return small_int(a, b, b > 1 ? log2up(b) : 0);
    case 'h': return ref(SP_HEAP);
    case 'r': return ref(SP_NONE);
    case 'p': return leaf(a, X_PTR, 0, 0, b, SP_NONE);
    case 'u': { swl_type *t = leaf(a, X_PTR, 0, 0, b, SP_NONE); t->loadable = 0; return t; }
    case 'c': case 't': return class_any(a, c == 't' ? SP_HEAP : SP_NONE);
    case 'a': return opaque_any(a);
    case 's': return product(a, k, n, 0);
    case 'o': return single(k[0].t, a, 0);
    case 'm': case 'd': return multi(k, n, a, c == 'd', 0);
    case '?': { swl_type *t = blob(a); t->xmode = X_HIDDEN; return t; }
    }
    return bad(SWL_KIND);
}
// tests: what a recorded metadata word stands for (boxed: an existential keeps such a value behind a pointer)
void swl_seed(const void *md, const swl_type *t, int boxed) {
    swl_type *c = zalloc(sizeof *c);
    *c = *t, c->noninline = boxed != 0;
    cache_add(md, c);
}
