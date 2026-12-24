#!/usr/bin/env python3
"""Random C and C++ programs through run.py's comparison, and the smallest version of each one that differs.

  gen.py --aot target/release/m27aot [--count N | --minutes M] [--seed S] [-j N] [--backends cranelift,c] [--out DIR]
  gen.py --print SEED                the program of one seed
  gen.py --aot ... --trace FILE...   where kept programs (DIR/g*.c) differ first: they print each hashed value and call

A program has a dozen functions with random signatures (narrow and wide integers, floats, structs and vectors by value and by
pointer, varargs, callbacks) and bodies, some in a second image that is translated too, and prints a hash after each call.
It is the same arm64 code on both sides, so signed overflow and the like don't matter. But the program has to be
deterministic: no addresses, no uninitialised memory, no NaN bits (the NaN of an invalid operation has its sign set in SSE,
not on arm64) in a hash or read back as another type (so scratch memory is one type's),
and no copysign, which could take the sign of one.
A program that differs is cut down statement by statement and written to DIR (default ./mismatch) with its flags."""
import argparse, os, random, re, shutil, sys, threading, time

import run as R

INT = ['int8_t', 'uint8_t', 'int16_t', 'uint16_t', 'int32_t', 'uint32_t', 'int64_t', 'uint64_t', 'bool']
FLT = ['float', 'double']
VEC = ['vi4', 'vf4', 'vd2', 'vu16', 'vs8', 'vf2']
OPT = ['-O0', '-O1', '-O2', '-O2', '-O3', '-Os', '-Oz']
EXTRA = ['', '', '-mcpu=apple-m1', '-mcpu=apple-m4', '-ffast-math -fno-finite-math-only', '-fno-vectorize -fno-slp-vectorize', '-mbranch-protection=standard',
         '-fno-omit-frame-pointer', '-fomit-frame-pointer', '-fstack-protector-all', '-march=armv8-a+nolse', '-fno-inline',
         '-mllvm -enable-machine-outliner=always', '-ffp-contract=off', '-march=armv8.6-a+fp16+bf16+i8mm']

R_TYPES = INT + FLT + VEC

HEAD = r'''#include <ctype.h>
#include <math.h>
#include <setjmp.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef __cplusplus
#define EXT extern "C" __attribute__((visibility("default")))
#else
#define EXT extern __attribute__((visibility("default")))
#endif
#define NOINL __attribute__((noinline))
typedef int32_t vi4 __attribute__((vector_size(16)));
typedef float vf4 __attribute__((vector_size(16)));
typedef double vd2 __attribute__((vector_size(16)));
typedef uint8_t vu16 __attribute__((vector_size(16)));
typedef int16_t vs8 __attribute__((vector_size(16)));
typedef float vf2 __attribute__((vector_size(8)));
EXT uint64_t H; EXT int depth, calls; EXT volatile int vol; EXT int64_t gi[16]; EXT double gd[16]; EXT uint8_t gb[64];
EXT int va_int(int n, ...); EXT double va_mix(const char *f, ...);
/* pointers that start as functions of the system's libraries and get others at run time */
EXT double (*pmath)(double, double); EXT int (*pchar)(int); EXT int (*pprint)(char *, size_t, const char *, ...);
/* every float to integer conversion: out of the type's range C's own is undefined, and a register's old upper bits then
   became an index past an array's end */
static inline int64_t f2i(double d) { int64_t r; __asm__("fcvtzs %0, %d1" : "=r"(r) : "w"(d)); return r; }
static inline void hi(uint64_t v) { H = (H ^ v) * 1099511628211u; H ^= H >> 31; }
static inline void hd(double d) { union { double d; uint64_t u; } x = {d}; volatile uint64_t u = x.u; hi((u & 0x7fffffffffffffffull) > 0x7ff0000000000000ull ? 7 : u); }
'''
TAIL = r'''uint64_t H = 14695981039346656037u; int depth, calls; volatile int vol; int64_t gi[16]; double gd[16]; uint8_t gb[64];
double (*pmath)(double, double) = fmax; int (*pchar)(int) = toupper; int (*pprint)(char *, size_t, const char *, ...) = snprintf;
int va_int(int n, ...) { va_list a; va_start(a, n); unsigned r = n; while (n-- > 0) r = r * 31 + va_arg(a, int); va_end(a); return r; }
double va_mix(const char *f, ...) { va_list a, b; va_start(a, f); va_copy(b, a); double r = 0; for (; *f; f++) switch (*f) {
  case 'i': r += va_arg(a, int); break; case 'l': r = r * 0.5 + (double)va_arg(a, int64_t); break; case 'd': { double d = va_arg(a, double); hd(d); r += d == d && fabs(d) < 1e30 ? d : 1; break; } }
  hi(va_arg(b, int)); va_end(a); va_end(b); return r; }
'''


class G:
    def __init__(self, seed):
        self.seed = seed
        r = self.r = random.Random(seed)
        self.cxx = r.random() < 0.35
        self.lib = r.random() < 0.4
        self.flags = ' '.join([r.choice(OPT), r.choice(EXTRA)]).strip()
        if '-mbranch' in self.flags and self.cxx: self.flags = '-O2'  # natively, unwinding fails on the signed return addresses
        self.structs, self.funcs, self.n, self.scr = [], [], 0, {}
        for i in range(r.randint(3, 7)): self.struct(i)
        for i in range(r.randint(6, 14)): self.func(i)
        self.lib = any(f[6] for f in self.funcs)
        self.calls = []
        for i in range(r.randint(10, 24)):
            self.vars = {}
            f = r.choice(self.funcs)
            self.calls.append([self.call(f, 1, stmt=True) + ' printf("%d %%016llx\\n", (unsigned long long)H);' % i])

    # types: ('i', name), ('f', name), ('v', name), ('s', index), ('p', type)
    def struct(self, i):
        r = self.r
        fs = []
        kind = r.random()
        for k in range(r.choice([1, 2, 2, 3, 3, 4, 5, 8])):
            if kind < 0.2: t = ('f', 'float')
            elif kind < 0.35: t = ('f', 'double')
            elif kind < 0.6: t = ('i', r.choice(INT))
            elif self.structs and r.random() < 0.15: t = ('s', r.randrange(len(self.structs)))
            elif r.random() < 0.05: t = ('v', r.choice(VEC))
            else: t = r.choice([('i', r.choice(INT)), ('f', r.choice(FLT))])
            fs.append((t, r.choice([0, 0, 0, 0, 2, 3]) if t[0] in 'if' else 0))
        if kind < 0.35: fs = fs[:4]
        self.structs.append(fs)

    def tn(self, t):
        return 'S%d' % t[1] if t[0] == 's' else self.tn(t[1]) + ' *' if t[0] == 'p' else t[1]

    def ty(self, ptr=True):
        r = self.r
        x = r.random()
        if x < 0.45: return ('i', r.choice(INT))
        if x < 0.65: return ('f', r.choice(FLT))
        if x < 0.85: return ('s', r.randrange(len(self.structs)))
        if x < 0.92 or not ptr: return ('v', r.choice(VEC))
        return ('p', r.choice([('i', r.choice(INT)), ('f', r.choice(FLT)), ('s', r.randrange(len(self.structs)))]))

    def lit(self, t):
        r = self.r
        if t[0] == 'i':
            v = r.choice([0, 1, 2, 3, 7, 8, 31, 63, 127, 128, 255, 256, 32767, 65535, 65536, 0x7fffffff, 0x80000000, 0xffffffff,
                          0x7fffffffffffffff, 0x8000000000000000, r.getrandbits(8), r.getrandbits(16), r.getrandbits(32), r.getrandbits(64)])
            return '(%s)%dull' % (t[1], v)
        if t[0] == 'f':
            return '(%s)%s' % (t[1], r.choice(['0.0', '1.0', '-1.0', '0.5', '-0.0', '1e10', '-3.25', '1e-3', '123456.789', '2147483648.0', '1e300', '-1e-300', '%.6f' % r.uniform(-1000, 1000)]))
        if t[0] == 'v': return '(%s){%s}' % (t[1], ', '.join(self.lit(('i', 'int8_t') if t[1] in ('vi4', 'vu16', 'vs8') else ('f', 'float')) for _ in range(2)))
        if t[0] == 's': return 'mk%d(%s)' % (t[1], self.lit(('i', 'int64_t')))

    def paths(self, name, t, w=False):
        """The scalars reachable from a variable."""
        if t[0] in 'if': yield name, t
        elif t[0] == 'v': yield '%s[%d]' % (name, self.r.randrange({'vi4': 4, 'vf4': 4, 'vd2': 2, 'vu16': 16, 'vs8': 8, 'vf2': 2}[t[1]])), \
            (('f', 'float') if t[1] in ('vf4', 'vf2') else ('f', 'double') if t[1] == 'vd2' else ('i', {'vi4': 'int32_t', 'vu16': 'uint8_t', 'vs8': 'int16_t'}[t[1]]))
        elif t[0] == 'p': yield from self.paths('(*%s)' % name, t[1])
        else:
            for k, (ft, n) in enumerate(self.structs[t[1]]):
                yield from self.paths('%s.m%d%s' % (name, k, '[%s]' % self.idx(n) if n else ''), ft)

    def idx(self, n):
        ints = [v for v, t in self.vars.items() if t[0] == 'i' and t[1] != 'bool']
        return '(unsigned)%s %% %d' % (self.r.choice(ints), n) if ints and self.r.random() < 0.5 else str(self.r.randrange(n))

    def scalar(self, w=False):
        c = [p for v, t in self.vars.items() for p in self.paths(v, t)]
        c += [('gi[%s]' % self.idx(16), ('i', 'int64_t')), ('gd[%s]' % self.idx(16), ('f', 'double')), ('gb[%s]' % self.idx(64), ('i', 'uint8_t'))]
        return self.r.choice(c)

    def conv(self, t, e, f):
        return '(%s)f2i(%s)' % (t[1], e) if t[0] == 'i' and f[0] == 'f' else '(%s)%s' % (t[1], e)

    def ex(self, t, d):
        """An expression of type t."""
        r = self.r
        if t[0] == 'p':
            c = [v for v, x in self.vars.items() if x == t[1]] 
            q = [v for v, x in self.vars.items() if x == t]
            if q and r.random() < 0.4: return r.choice(q)
            return '&' + r.choice(c) if c else '(%s)scratch(%d)' % (self.tn(t), self.scr.setdefault(self.tn(t), len(self.scr)) * 4 + r.randrange(4))
        same = [v for v, x in self.vars.items() if x == t]
        if t[0] == 's':
            if same and r.random() < 0.7 or d > 2: return r.choice(same) if same else self.lit(t)
            f = [f for f in self.funcs if f[1] == t]
            if f and r.random() < 0.5: return self.call(r.choice(f), d + 1)
            return self.lit(t)
        if t[0] == 'v':
            if d > 2 or r.random() < 0.3: return r.choice(same) if same else self.lit(t)
            a, b = self.ex(t, d + 1), self.ex(t, d + 1)
            fl = t[1] in ('vf4', 'vd2', 'vf2')
            return '(%s %s %s)' % (a, r.choice('+-*' if fl else '+-*&|^'), b)
        x = r.random()
        if d > 3 or x < 0.2: return self.conv(t, *self.scalar())
        if x < 0.27: return self.lit(t)
        if x < 0.33:
            f = [f for f in self.funcs if f[1] and f[1][0] in 'if']
            if f:
                f = r.choice(f)
                return self.conv(t, self.call(f, d + 1), f[1])
        if x < 0.36: return '(%s)va_int(%s)' % (t[1], self.vaint(d))
        if x < 0.39: return self.conv(t, self.vamix(d), ('f', 'double'))
        if x < 0.41:
            q = r.randrange(3)
            # + 0.0: which zero fmax and fmin return is up to the library
            if q == 0: return self.conv(t, '((*pmath)(%s, %s) + 0.0)' % (self.ex(('f', 'double'), d + 1), self.ex(('f', 'double'), d + 1)), ('f', 'double'))
            if q == 1: return '(%s)(*pchar)(%s & 127)' % (t[1], self.ex(('i', 'int32_t'), d + 1))
            return '(%s)({ char b[80]; int n = (*pprint)(b, 80, "%%d %%g %%s %%llx", %s, %s, "x", (unsigned long long)%s); hi(b[0] ^ b[n - 1] << 8); n; })' % (t[1], self.ex(('i', 'int32_t'), d + 1), self.ex(('f', 'double'), d + 1), self.ex(('i', 'uint64_t'), d + 1))
        if x < 0.46: return '(%s ? %s : %s)' % (self.cond(d + 1), self.ex(t, d + 1), self.ex(t, d + 1))
        if t[0] == 'f':
            if x < 0.56: return '(%s)%s(%s)' % (t[1], r.choice(['sqrt', 'fabs', 'floor', 'ceil', 'trunc', 'round', 'rint', 'sqrtf', 'fabsf', 'floorf', 'roundf', 'nearbyint']), self.ex(t, d + 1))
            if x < 0.60: return '(%s)%s(%s, %s)' % (t[1], r.choice(['fmin', 'fmax', 'fminf', 'fmaxf', 'fmod']), self.ex(t, d + 1), self.ex(t, d + 1))
            if x < 0.64: return '(%s)fma(%s, %s, %s)' % (t[1], self.ex(t, d + 1), self.ex(t, d + 1), self.ex(t, d + 1))
            if x < 0.72: return '(%s)%s' % (t[1], self.ex(('i', r.choice(INT)), d + 1))
            return '(%s %s %s)' % (self.ex(t, d + 1), r.choice('++--**/'), self.ex(t, d + 1))
        if x < 0.52: return self.conv(t, self.ex(('f', r.choice(FLT)), d + 1), ('f', ''))
        if x < 0.58:
            w = r.choice(['32', '64'])
            return '(%s)%s((uint%s_t)%s%s)' % (t[1], {'32': r.choice(['__builtin_clz', '__builtin_ctz', '__builtin_popcount', '__builtin_bswap32', '__builtin_bitreverse32']), '64': r.choice(['__builtin_clzll', '__builtin_ctzll', '__builtin_popcountll', '__builtin_bswap64', '__builtin_bitreverse64'])}[w], w, self.ex(('i', 'uint64_t'), d + 1), ' | 1')
        if x < 0.61: return '(%s)(((__int128)%s * %s) >> %d)' % (t[1], self.ex(('i', r.choice(['int64_t', 'uint64_t'])), d + 1), self.ex(('i', 'int64_t'), d + 1), r.randrange(127))
        if x < 0.64: return '(%s)__builtin_%s_overflow(%s, %s, &%s)' % (t[1], r.choice(['add', 'sub', 'mul']), self.ex(('i', 'int64_t'), d + 1), self.ex(('i', 'int32_t'), d + 1), 'ov%d' % r.randrange(2))
        if x < 0.68: return '(%s)%s' % (t[1], self.cond(d + 1))
        if x < 0.72: return '(%s)(%s%s)' % (t[1], r.choice(['~', '-']), self.ex(t, d + 1))
        w = ('i', r.choice(['int32_t', 'uint32_t', 'int64_t', 'uint64_t', 'int16_t', 'int8_t']))
        o = r.choice(['+', '-', '*', '&', '|', '^', '<<', '>>', '+', '-', '/', '%'])
        b = self.ex(w, d + 1)
        if o in ('<<', '>>'): b = '(%s & %d)' % (b, 63 if '64' in w[1] else 31)
        if o in '/%': b = '(%s | 1)' % b
        return '(%s)(%s %s %s)' % (t[1], self.ex(w, d + 1), o, b)

    def vaint(self, d):
        n = self.r.randint(0, 11)
        return ', '.join([str(n)] + [self.ex(('i', self.r.choice(INT[:6])), d + 2) for _ in range(n)])

    def vamix(self, d):
        f = ''.join(self.r.choice('ild') for _ in range(self.r.randint(0, 12)))
        t = {'i': ('i', 'int32_t'), 'l': ('i', 'int64_t'), 'd': ('f', 'double')}
        return 'va_mix(%s)' % ', '.join(['"%s"' % ('i' + f)] + [self.ex(t[c], d + 2) for c in 'i' + f])

    def cond(self, d):
        r = self.r
        if d > 3 or r.random() < 0.15: return '(%s != 0)' % self.scalar()[0]
        if r.random() < 0.25: return '(%s %s %s)' % (self.cond(d + 1), r.choice(['&&', '||']), self.cond(d + 1))
        t = r.choice([('i', r.choice(INT)), ('i', r.choice(INT)), ('f', r.choice(FLT))])
        return '(%s %s %s)' % (self.ex(t, d + 1), r.choice(['<', '<=', '>', '>=', '==', '!=']), self.ex(t, d + 1))

    def call(self, f, d, stmt=False):
        r = self.r
        args = [self.ex(p, d + 1) for p in f[2]]
        if f[3]: args.append(r.choice(['cb0', 'cb1', 'cb2']))
        s = '%s(%s)' % (r.choice([f[0], f[0], '(*p%s)' % f[0]]), ', '.join(args))
        if not stmt: return s
        return self.hash('({ %s t = %s; t; })' % (self.tn(f[1]), s), f[1]) if f[1] else s + ';'

    def hash(self, e, t):
        if t[0] == 'i': return 'hi((uint64_t)%s);' % e
        if t[0] == 'f': return 'hd(%s);' % e
        return 'h%s(%s);' % (t[1], e)

    def block(self, d, n):
        keep = dict(self.vars)
        b = self.stmts(d, n)
        self.vars = keep
        return b

    def stmts(self, d, n):
        r = self.r
        out = []
        for _ in range(n):
            x = r.random()
            self.n += 1
            if x < 0.2 or d == 0 and not self.vars:
                t = self.ty()
                e = self.ex(t, 0)
                v = 'v%d' % self.n
                if t[0] == 'p' and e.startswith('&') and False: continue
                self.vars[v] = t
                out.append(['%s %s = %s;' % (self.tn(t), v, e), 'decl'])
            elif x < 0.5:
                p, t = self.scalar()
                op = r.choice(['=', '=', '+=', '-=', '*='] + ([] if t[0] == 'f' or t[1] == 'bool' else ['^=', '|=', '&=']))
                out.append(['%s %s %s;' % (p, op, self.ex(t, 0))])
            elif x < 0.58 and self.vars:
                v = r.choice(list(self.vars))
                t = self.vars[v]
                if t[0] != 'p': out.append(['%s = %s;' % (v, self.ex(t, 0))])
            elif x < 0.66: p = self.scalar(); out.append([self.hash(*p)])
            elif x < 0.70 and self.funcs: out.append([self.call(r.choice(self.funcs), 1, True)])
            elif x < 0.72: out.append([r.choice(['pmath = fmin;', 'pmath = fmax;', 'pmath = fmod;', 'pmath = fdim;', 'pmath = mine2;', 'pchar = tolower;', 'pchar = toupper;', 'pchar = abs;'])])
            elif d > 2: continue
            else:
                body = self.block(d + 1, r.randint(1, 4))
                if x < 0.80:
                    out.append(['if (%s) {' % self.cond(0), body, '}'])
                    if r.random() < 0.5:
                        out[-1][2:] = ['} else {', self.block(d + 1, r.randint(1, 3)), '}']
                elif x < 0.89:
                    i = 'i%d' % self.n
                    out.append(['for (int %s = %d; %s < %d; %s += %d) { if (H & 256) hi(%s);' % (i, r.randint(-3, 3), i, r.randint(1, 40), i, r.randint(1, 3), i), body,
                                r.choice(['', 'if (%s) break; ' % self.cond(1), 'if (%s) continue; ' % self.cond(1)]) + '}'])
                elif x < 0.95 or not self.cxx:
                    cs = ['switch ((int)%s & 15) {' % self.ex(('i', 'int32_t'), 1)]
                    for k in r.sample(range(16), r.randint(3, 14)):
                        cs += ['case %d: {' % k, self.block(3, r.randint(1, 2)), r.choice(['} break;', '} break;', '} // fall through'])]
                    out.append(cs + ['}'])
                else:
                    out.append(['try {', body, 'if (%s) throw (int)%s; } catch (int e) { hi(e); } catch (double e) { hd(e); }' % (self.cond(1), self.ex(('i', 'int32_t'), 2))])
        return out

    def func(self, i):
        r = self.r
        ret = self.ty(False) if r.random() < 0.9 else None
        ps = [self.ty() for _ in range(r.choice([0, 1, 2, 3, 4, 6, 8, 9, 10, 12, 15]))]
        cb = r.random() < 0.15
        self.vars = {'a%d' % k: p for k, p in enumerate(ps)}
        body = self.stmts(0, r.randint(2, 8))
        if cb: body.append(['hi(cb(%s, %s));' % (self.ex(('i', 'int32_t'), 1), self.ex(('f', 'double'), 1))])
        if r.random() < 0.15: body.append(['{ int32_t q[24]; for (int k = 0; k < 24; k++) q[k] = (int32_t)(gi[k & 15] * (k * 2654435761u)); qsort(q, 24, 4, %s); for (int k = 0; k < 24; k++) hi(q[k]); }' % r.choice(['cmpi', 'cmpu'])])
        if self.cxx and r.random() < 0.4: body.append(['if (%s) throw %s;' % (self.cond(1), self.ex(r.choice([('i', 'int32_t'), ('f', 'double')]), 2))])
        rv = self.ex(ret, 0) if ret else ''
        self.funcs.append(('f%d' % i, ret, ps, cb, body, rv, self.lib and r.random() < 0.5))

    def proto(self, f):
        ps = ['%s a%d' % (self.tn(p), k) for k, p in enumerate(f[2])] + (['int64_t (*cb)(int32_t, double)'] if f[3] else [])
        return '%s %s(%s)' % (self.tn(f[1]) if f[1] else 'void', f[0], ', '.join(ps) or 'void')

    def drop_unused(self):
        """Takes out functions that nothing left refers to."""
        while True:
            text = str(self.calls) + ''.join(str(f[4]) + str(f[5]) for f in self.funcs)
            used = [f for f in self.funcs if any('%s%s' % (f[0], c) in text for c in '(),')]
            if len(used) == len(self.funcs): return
            self.funcs[:] = used

    def source(self, lib=False):
        o = [HEAD]
        for i, fs in enumerate(self.structs):
            o.append('typedef struct { %s } S%d;' % (' '.join('%s m%d%s;' % (self.tn(t), k, '[%d]' % n if n else '') for k, (t, n) in enumerate(fs)), i))
        for v, n in (('vi4', 4), ('vf4', 4), ('vd2', 2), ('vu16', 16), ('vs8', 8), ('vf2', 2)):
            o.append('static NOINL void h%s(%s v) { for (int k = 0; k < %d; k++) %s(v[k]); }' % (v, v, n, 'hd' if v in ('vf4', 'vd2', 'vf2') else 'hi'))
        for i, fs in enumerate(self.structs):
            h, m = [], []
            for k, (t, n) in enumerate(fs):
                for q in range(n or 1):
                    p = 'm%d%s' % (k, '[%d]' % q if n else '')
                    h.append(self.hash('s.' + p, t))
                    m.append('s.%s = %s;' % (p, 'mk%d(x + %d)' % (t[1], k) if t[0] == 's' else '(%s){(%s)(x + %d)}' % (t[1], 'float' if t[1] in ('vf4', 'vf2', 'vd2') else 'int8_t', k) if t[0] == 'v' else '(%s)(x * %d + %d)' % (t[1], q * 7 + 1, k)))
            o.append('static NOINL void h%d(S%d s) { %s }\nstatic NOINL S%d mk%d(int64_t x) { S%d s; memset(&s, 0, sizeof s); %s return s; }' % (i, i, ' '.join(h), i, i, i, ' '.join(m)))
        o.append('static uint64_t scr[160][64]; static NOINL void *scratch(int k) { return scr[k]; }\nstatic int64_t cb0(int32_t a, double b) { hi(a); return a + 1; } static int64_t cb1(int32_t a, double b) { hd(b); return gi[a & 15]; } static int64_t cb2(int32_t a, double b) { gd[a & 15] = b; return (int64_t)a << 20; }')
        o.append('static double mine2(double a, double b) { return a > b ? a : 1; } static int cmpi(const void *a, const void *b) { int32_t x = *(int32_t *)a, y = *(int32_t *)b; return x < y ? -1 : x > y; } static int cmpu(const void *a, const void *b) { uint32_t x = *(uint32_t *)a, y = *(uint32_t *)b; hi(1); return x < y ? 1 : x > y ? -1 : 0; }')
        for f in self.funcs:
            o.append('EXT %s; static %s = %s;' % (self.proto(f), self.proto(f).replace(' %s(' % f[0], ' (*volatile p%s)(' % f[0], 1), f[0]))
        for f in self.funcs:
            if f[6] == lib:
                back = 'return %s;' % f[5] if f[1] else 'return;'
                o.append('NOINL %s {\n  int64_t ov0 = 0, ov1 = 0; if (depth > 6 || ++calls > 20000) return%s; depth++;' % (self.proto(f), ' ' + self.zero(f[1]) if f[1] else ''))
                o += self.flat(f[4], 1)
                o.append('  hi(ov0 ^ ov1); %s\n}' % ('{ %s r = %s; depth--; return r; }' % (self.tn(f[1]), f[5]) if f[1] else 'depth--;'))
        if not lib:
            o.append(TAIL + 'int main(void) { int64_t ov0, ov1; setvbuf(stdout, 0, _IOLBF, 0); for (int i = 0; i < 16; i++) gi[i] = i * 0x123456789abcll - 5, gd[i] = i * 1.25 - 3; for (int i = 0; i < 64; i++) gb[i] = i * 37;')
            for c in self.calls:
                o.append('  ' + ('try { %s } catch (int e) { depth = 0; hi(e); printf("threw %%d\\n", e); } catch (double e) { depth = 0; hd(e); printf("threw d\\n"); }' % c[0] if self.cxx else c[0]))
            o.append('  return (int)(H & 127);\n}')
        return '\n'.join(o) + '\n'

    def zero(self, t):
        return '0' if t[0] in 'if' else 'mk%d(1)' % t[1] if t[0] == 's' else '(%s){0}' % t[1]

    def flat(self, b, d):
        o = []
        for s in b:
            for x in s:
                if isinstance(x, list): o += self.flat(x, d + 1)
                elif x != 'decl': o.append('  ' * d + x)
        return o


def compiler(g):
    return (['clang++', '-std=c++17'] if g.cxx else ['clang', '-std=gnu11']) + g.flags.split() + [
        '-target', 'arm64-apple-macos14', '-w', '-Wno-c++11-narrowing', '-fno-strict-aliasing', '-fwrapv']


class Test:
    """Builds and compares one program in its own directory."""

    def __init__(self, a, top, g):
        self.a, self.g, self.d = a, g, os.path.join(top, 'g%d' % g.seed)
        self.kind = None  # did it crash: natively, translated

    def run(self, backend):
        shutil.rmtree(self.d, ignore_errors=True)
        os.makedirs(os.path.join(self.d, 'arm'))
        x = os.path.join(self.d, 'x')
        os.makedirs(x)
        cc = compiler(self.g)
        p, ext = os.path.join(self.d, 'arm', 'p'), '.cpp' if self.g.cxx else '.c'
        with open(p + ext, 'w') as f: f.write(self.g.source())
        link = []
        if self.g.lib:
            l = os.path.join(self.d, 'arm', 'libl.dylib')
            with open(l + ext, 'w') as f: f.write(self.g.source(True))
            R.sh(cc + [l + ext, '-dynamiclib', '-undefined', 'dynamic_lookup', '-install_name', '@rpath/libl.dylib', '-o', l])
            link = [l, '-Xlinker', '-rpath', '-Xlinker', '@executable_path']
        R.sh(cc + [p + ext, R.guard('arm64', os.path.join(self.d, 'arm')), '-o', p] + link)
        began = time.time()
        want = self.want = R.run(p, timeout=20)
        if time.time() - began > 5 or want[0] == 'timeout' or not 0 <= want[0] < 128 or want[:2] != R.run(p, timeout=20)[:2]: return None
        try:
            if self.g.lib: R.translate(self.a.aot, self.a.rt, backend, l, os.path.join(x, 'libl.dylib'), os.path.join(self.d, 'w'))
            self.log = R.translate(self.a.aot, self.a.rt, backend, p, os.path.join(x, 'p'), os.path.join(self.d, 'w'))
        except R.Fail as e:
            return 'translate: %s' % e
        got = R.runs(os.path.join(x, 'p'), want, self.a.again, timeout=60)
        self.got = got
        if got[:2] == want[:2]: return ''
        self.kind = (want[0] == 'timeout' or want[0] > 127 or want[0] < 0, got[0] == 'timeout' or got[0] > 127 or got[0] < 0)
        if any(R.run(p, timeout=20)[:2] != want[:2] for _ in range(4)): return None  # differs from itself now and then
        t = R.diff(want, got, 6)
        if got[0] != want[0]: t += '\n  ' + '\n  '.join(l[:200] for l in got[2].decode(errors='replace').splitlines()[:4])
        return t

    def bad(self, backend, first):
        try: t = self.run(backend)
        except R.Fail: return False
        return bool(t) and t.startswith('translate') == first.startswith('translate') and self.kind == self.was

    def reduce(self, backend, first, limit):
        """Drops calls, then statements, while the program still differs."""
        g, end, self.was = self.g, time.time() + limit, self.kind

        def lists(b):
            yield b
            for s in b:
                for x in s:
                    if isinstance(x, list): yield from lists(x)

        def shrink(l):
            n, hit = max(len(l) // 2, 1), False
            while l and time.time() < end:
                i = len(l) - n
                while i > -n and time.time() < end:
                    lo = max(i, 0)
                    cut = l[lo:i + n]
                    del l[lo:i + n]
                    if self.bad(backend, first): hit = True
                    else: l[lo:lo] = cut
                    i -= n
                if n == 1: break
                n //= 2
            return hit

        shrink(g.calls)
        for f in g.funcs[::-1]:
            keep = f[4][:]
            f[4][:] = []
            if not self.bad(backend, first): f[4][:] = keep
        again = True
        while again and time.time() < end:
            again = False
            for f in g.funcs[::-1]:
                for l in list(lists(f[4])): again |= shrink(l)
        g.drop_unused()

        def simpler(x):
            """x with one parenthesised part after another replaced by a constant."""
            i = 0
            while time.time() < end:
                i = x.find('(', i)
                if i < 0: return
                d = 0
                for j in range(i, len(x)):
                    d += (x[j] == '(') - (x[j] == ')')
                    if not d: break
                i += 1
                # not the arguments of a call
                if j - i > 3 and x[i:j] not in R_TYPES and not (i > 1 and (x[i - 2].isalnum() or x[i - 2] in '_)')): yield i, x[:i - 1] + '(1)' + x[j + 1:]

        def cut(get, put):
            i = 0
            while time.time() < end:
                x = get()
                for at, y in simpler(x):
                    if at <= i: continue
                    put(y)
                    if self.bad(backend, first): break
                    put(x)
                else: return
                i = at

        for n, f in enumerate(g.funcs):
            for l in list(lists(f[4])):
                for s in l:
                    for k, x in enumerate(s):
                        if isinstance(x, str) and '(' in x:
                            def put(y, s=s, k=k): s[k] = y
                            cut(lambda s=s, k=k: s[k], put)
            if f[1]:
                def put(y, n=n): g.funcs[n] = g.funcs[n][:5] + (y,) + g.funcs[n][6:]
                cut(lambda n=n: g.funcs[n][5], put)
        g.drop_unused()
        for fl in ('-O0', '-O1', g.flags.split()[0]):
            old, g.flags = g.flags, fl
            if self.bad(backend, first): break
            g.flags = old


class Batch:
    """Many programs as one (starting a new binary is what takes the time): each one's names get its seed, a line
    `= SEED` goes before its output. Which of them differ: they are then run on their own."""

    def __init__(self, a, top, seeds):
        self.a, self.d, self.gs = a, os.path.join(top, 'b%d' % seeds[0]), [G(s) for s in seeds]

    def objects(self, lib):
        objs = []
        for g in self.gs:
            if lib and not g.lib: continue
            src = re.sub(r'\b(f\d+|H|depth|calls|vol|gi|gd|gb|va_int|va_mix|pmath|pchar|pprint|main)\b', r'\1_%d' % g.seed, g.source(lib))
            p = os.path.join(self.d, 'arm', '%d%s' % (g.seed, '-lib' if lib else ''))
            f = p + ('.cpp' if g.cxx else '.c')
            with open(f, 'w') as h: h.write(src.replace('int main_', 'extern "C" int main_') if g.cxx else src)
            try: R.sh(compiler(g) + ['-c', f, '-o', p + '.o'])
            except R.Fail as e:
                if g.lib: raise
                print('seed %d does not build: %s' % (g.seed, e), flush=True)
                self.gs.remove(g)
                continue
            objs.append(p + '.o')
        return objs

    def run(self, backend):
        """The seeds to look at one by one."""
        seeds, arm, x = [g.seed for g in self.gs], os.path.join(self.d, 'arm'), os.path.join(self.d, 'x')
        shutil.rmtree(self.d, ignore_errors=True)
        os.makedirs(arm)
        os.makedirs(x)
        p, l = os.path.join(arm, 'p'), os.path.join(arm, 'libl.dylib')
        try:
            lib, link = self.objects(True), []
            tgt = ['clang++', '-target', 'arm64-apple-macos14']
            if lib:
                R.sh(tgt + lib + ['-dynamiclib', '-undefined', 'dynamic_lookup', '-install_name', '@rpath/libl.dylib', '-o', l])
                link = [l, '-Xlinker', '-rpath', '-Xlinker', '@executable_path']
            objs = self.objects(False)
            with open(p + '.c', 'w') as f:
                f.write('int printf(const char *, ...);\n' + ''.join('int main_%d(void);\n' % g.seed for g in self.gs) + 'int main(void) {\n' +
                        ''.join('  printf("= %d\\n"); printf("exit %%d\\n", main_%d());\n' % (g.seed, g.seed) for g in self.gs) + '}\n')
            R.sh(['clang', '-target', 'arm64-apple-macos14', '-c', p + '.c', '-o', p + '.o'])
            R.sh(tgt + objs + [p + '.o', R.guard('arm64', arm), '-o', p] + link)
            want = R.run(p, timeout=40)
            if want[0] != 0: return seeds
            if lib: R.translate(self.a.aot, self.a.rt, backend, l, os.path.join(x, 'libl.dylib'), os.path.join(self.d, 'w'))
            R.translate(self.a.aot, self.a.rt, backend, p, os.path.join(x, 'p'), os.path.join(self.d, 'w'))
        except R.Fail: return seeds
        got = R.runs(os.path.join(x, 'p'), want, self.a.again, timeout=200)
        if got[:2] == want[:2]: return []
        def parts(out): return {int(t.split(None, 1)[0]): t for t in out.decode(errors='replace').split('= ')[1:]}
        u, v = parts(want[1]), parts(got[1])
        return [s for s in seeds if u.get(s) != v.get(s)] or seeds


class Kept:
    """A program written by an earlier run, printing what it hashes."""
    seed = 0

    def __init__(self, f):
        b, ext = os.path.splitext(f)
        self.cxx, l = ext == '.cpp', b + '-lib' + ext
        self.lib = os.path.exists(l)
        self.text = [open(x).read() for x in ([f, l] if self.lib else [f])]
        self.flags = self.text[0].split('\n')[0][3:].split(' (was ')[0]

    def source(self, lib=False):
        t = self.text[lib].replace('static inline void hi(uint64_t v) { H', 'static inline void hi(uint64_t v) { printf("hi %llx\\n", (long long)v); H')
        return re.sub(r'(NOINL [^\n]*?(f\d+)\([^\n]*\{\n[^\n]*depth\+\+;)', r'\1 printf("in \2\\n");', t)


def trace(a, top):
    for f in a.trace:
        t = Test(a, top, Kept(f))
        for b in a.backends.split(','):
            r = t.run(b)
            print('%s %s (%s): %s' % (f, b, t.g.flags, 'unstable natively' if r is None else r or 'no difference with trace output'))
            if not r: continue
            x, y = ([l for l in t[1].decode(errors='replace').splitlines()] for t in (t.want, t.got))
            n = next((i for i, (u, v) in enumerate(zip(x, y)) if u != v), min(len(x), len(y)))
            print('  line %d of %d and %d\n    ' % (n, len(x), len(y)) + '\n    '.join(x[max(0, n - 12):n]))
            print('  native:\n    %s\n  translated:\n    %s' % ('\n    '.join(x[n:n + 4]), '\n    '.join(y[n:n + 4])), flush=True)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    if len(sys.argv) > 2 and sys.argv[1] == '--print':
        g = G(int(sys.argv[2]))
        print('// ' + g.flags + '\n' + g.source() + ('// ---- library\n' + g.source(True) if g.lib else ''))
        return
    R.options(p)
    p.add_argument('--count', type=int, default=0)
    p.add_argument('--minutes', type=float, default=0)
    p.add_argument('--seed', type=int, default=int(time.time()))
    p.add_argument('--seeds', type=lambda t: [int(x) for x in t.split(',')], help='these, instead of a range')
    p.add_argument('--batch', type=int, default=16, help='programs in one binary')
    p.add_argument('--out', default='mismatch')
    p.add_argument('--reduce', type=float, default=240, help='seconds to spend on making one mismatch small')
    p.add_argument('--stop', type=int, default=12, help='mismatches after which to stop')
    p.add_argument('--trace', nargs='+')
    a = p.parse_args()
    top = R.setup(a)
    if a.trace: return trace(a, top)
    os.makedirs(a.out, exist_ok=True)
    stats, lock, end = {'ok': 0, 'skipped': 0, 'MISMATCH': 0, 'nobuild': 0}, threading.Lock(), time.time() + a.minutes * 60 if a.minutes else 0
    count, nxt, back = (len(a.seeds) if a.seeds else a.count), [0], a.backends.split(',')

    def work():
        while True:
            with lock:
                i = nxt[0]
                n = min(a.batch, count - i) if count else a.batch
                if n <= 0 or end and time.time() > end or stats['MISMATCH'] >= a.stop: return
                nxt[0] += n
            seeds = a.seeds[i:i + n] if a.seeds else list(range(a.seed + i, a.seed + i + n))
            for b in back:
                t = Batch(a, top, seeds)
                one = t.run(b) if n > 1 else seeds
                shutil.rmtree(t.d, ignore_errors=True)
                with lock: stats['ok'] += n - len(one)
                for s in one: single(s, b)

    def single(s, b):
        g = G(s)
        t = Test(a, top, g)
        try: r = t.run(b)
        except R.Fail as e:
            r, k = str(e), 'nobuild'
            if stats['nobuild'] < 3: print('seed %d does not build (%s): %s' % (s, g.flags, r[:600]), flush=True)
        else:
            if r is None: print('seed %d: unstable or too slow natively' % s, flush=True)
            k = 'skipped' if r is None else 'MISMATCH' if r else 'ok'
        with lock: stats[k] += 1
        if k == 'MISMATCH':
            fl = g.flags
            t.reduce(b, r, a.reduce)
            n = os.path.join(a.out, 'g%d-%s' % (s, b))
            ext = '.cpp' if g.cxx else '.c'
            small = t.run(b)
            for lib in ([False, True] if g.lib else [False]):
                with open(n + ('-lib' if lib else '') + ext, 'w') as f: f.write('// %s (was %s)\n' % (g.flags, fl) + g.source(lib))
            with lock: print('MISMATCH %s seed %d: %s%s%s -> %s\n%s\n  small: %s' % (b, s, fl, ' c++' if g.cxx else '', ' lib' if g.lib else '', n + ext, r, small), flush=True)
        shutil.rmtree(t.d, ignore_errors=True)

    ts = [threading.Thread(target=work) for _ in range(a.j)]
    for t in ts: t.start()
    for t in ts: t.join()
    print('%d programs: %s' % (sum(stats.values()), ', '.join('%d %s' % (v, k) for k, v in stats.items())))
    if not a.work: shutil.rmtree(top)


if __name__ == '__main__':
    main()
