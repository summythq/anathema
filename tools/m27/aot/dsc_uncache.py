"""Undo the dyld shared cache's optimizations on an image cut out of it, so m27aot sees a normal arm64 dylib.

`cut()` copies an image's bytes, which leaves it in cache form:
  * no rebase or bind info: data pointers are still slide-info v5 values (cache base + 34-bit offset, auth bits on
    top), and pointers into other images are plain cache addresses;
  * stubs and GOTs are bypassed: a cross-image call is `b`/`bl` to a cache-wide stub island
    (`adrp x17; add x17; ldr x16,[x17]; braa x16,x17`) that loads a shared GOT slot outside the image, and a
    cross-image data reference is `adrp` + `ldr` from that shared GOT, or `adrp` + `add` straight to the target;
  * the 32-bit offsets Swift metadata has to GOT slots (protocols, types and requirements of other images) lead to
    that shared GOT too.

`analyze()` reads the image (cache addresses, original file offsets) plus the cache and returns:
  * patched instruction words: island branches retargeted to new stubs, shared-GOT adrp/ldr and adrp/add pairs
    retargeted to new GOT slots (an `add` becomes an `ldr` of the slot, which yields the same address);
  * the bytes of a new __XCACHE segment holding those stubs (`adrp x16; ldr x16,[x16,#slot]; br x16`) and slots;
  * every pointer location in the image with what it points at: a rebase inside the image or a bind to
    (symbol, addend) in another image.
dsc_normalize.py lays the segment out and turns the pointer list into LC_DYLD_CHAINED_FIXUPS, which m27aot reads.
"""
import bisect, glob, struct

CACHE = '/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld/dyld_shared_cache_arm64e'
PAGE = 0x1000
LC_SEGMENT_64, LC_SYMTAB, LC_ID_DYLIB, LC_DYLD_EXPORTS_TRIE = 0x19, 0x2, 0xd, 0x80000033
DYLIB_CMDS = {0xc, 0x80000018, 0x8000001f, 0x80000023}  # load, weak, reexport, upward: these get ordinals
LC_REEXPORT_DYLIB = 0x8000001f
STUB_SIZE = 12
PROTO_SIZE = 80  # protocol_t through _demangledName; size field says 72 (up to flags)


class Cache:
    def __init__(self, prefix=CACHE):
        self.prefix = prefix
        self.maps = []  # (addr, size, fileoff, file, slideoff, slidesize)
        for f in sorted(glob.glob(prefix + '*')):
            if f.endswith(('.map', '.atlas')) or '.symbols' in f:
                continue
            with open(f, 'rb') as h:
                hd = h.read(0x4000)
            o, c = struct.unpack_from('<II', hd, 0x138)
            for i in range(c):
                a, s, fo, so, ss = struct.unpack_from('<QQQQQ', hd, o + i * 56)
                self.maps.append((a, s, fo, f, so, ss))
        self.maps.sort()
        self.fh = {}
        self.slide = {}
        self.page_ptrs = {}

    def _map(self, addr):
        for m in self.maps:
            if m[0] <= addr < m[0] + m[1]:
                return m
        return None

    def _f(self, f):
        if f not in self.fh:
            self.fh[f] = open(f, 'rb')
        return self.fh[f]

    def read(self, addr, n):
        m = self._map(addr)
        if not m:
            return None
        h = self._f(m[3])
        h.seek(m[2] + addr - m[0])
        return h.read(n)

    def u64(self, addr):
        b = self.read(addr, 8)
        return struct.unpack('<Q', b)[0] if b else None

    def _slide(self, m):
        if m not in self.slide:
            h = self._f(m[3])
            h.seek(m[4])
            si = h.read(m[5])
            ver, ps, cnt, _ = struct.unpack_from('<IIII', si, 0)
            assert ver == 5, f'slide info v{ver}'
            va = struct.unpack_from('<Q', si, 16)[0]
            self.slide[m] = (ps, va, struct.unpack_from(f'<{cnt}H', si, 24))
        return self.slide[m]

    def ptrs_in(self, lo, hi):
        """Addresses in [lo, hi) that the cache's slide info marks as pointers."""
        out = []
        a = lo
        while a < hi:
            m = self._map(a)
            if not m or not m[5]:
                a = (a // 0x4000 + 1) * 0x4000
                continue
            ps, va, starts = self._slide(m)
            pg = (a - m[0]) // ps
            key = (m[0], pg)
            if key not in self.page_ptrs:
                locs = []
                st = starts[pg] if pg < len(starts) else 0xffff
                if st != 0xffff:
                    loc = m[0] + pg * ps + st
                    while True:
                        locs.append(loc)
                        n = (self.u64(loc) >> 52) & 0x7ff
                        if not n:
                            break
                        loc += n * 8
                self.page_ptrs[key] = locs
            pend = m[0] + (pg + 1) * ps
            out += [x for x in self.page_ptrs[key] if lo <= x < hi]
            a = pend
        return out

    def is_ptr(self, addr):
        return addr in self.ptrs_in(addr, addr + 8)

    def decode(self, v):
        """slide v5 value -> (target, high8)."""
        target = 0x180000000 + (v & ((1 << 34) - 1))
        high8 = 0 if v >> 63 else (v >> 34) & 0xff
        return target, high8


def load_cmds(d):
    n = struct.unpack_from('<I', d, 16)[0]
    o, out = 32, []
    for _ in range(n):
        c, s = struct.unpack_from('<II', d, o)
        out.append((o, c, s))
        o += s
    return out


def segments(d):
    segs = []
    for o, c, _ in load_cmds(d):
        if c == LC_SEGMENT_64:
            name, va, vs, fo, fs = struct.unpack_from('<16sQQQQ', d, o + 8)
            nsect = struct.unpack_from('<I', d, o + 64)[0]
            sects = []
            for i in range(nsect):
                s = o + 72 + i * 80
                sn = d[s:s + 16].rstrip(b'\0').decode()
                addr, size, off = struct.unpack_from('<QQI', d, s + 32)
                flags = struct.unpack_from('<I', d, s + 64)[0]
                sects.append((sn, addr, size, off, flags))
            segs.append((name.rstrip(b'\0').decode(), va, vs, fo, fs, sects))
    return segs


def trie_exports(t):
    """[(offset, name, resolver offset or None)] of an export trie; re-exports have no address and are left out."""
    def uleb(p):
        v = sh = 0
        while True:
            b = t[p]
            p += 1
            v |= (b & 0x7f) << sh
            sh += 7
            if b < 0x80:
                return v, p

    out, todo = [], [(0, b'')]
    while todo:
        o, name = todo.pop()
        size, p = uleb(o)
        if size:
            flags, q = uleb(p)
            if not flags & 8:
                at, q = uleb(q)
                out.append((at, name.decode(), uleb(q)[0] if flags & 0x10 else None))
        p += size
        n = t[p]
        p += 1
        for _ in range(n):
            e = t.index(b'\0', p)
            child, q = uleb(e + 1)
            todo.append((child, name + t[p:e]))
            p = q
    return out


class Index:
    """Every image of the cache: address ranges, load commands, exports, reexports."""

    def __init__(self, cache):
        self.cache = cache
        self.ranges, self.headers, self.reexports, self.exports = [], {}, {}, {}
        with open(cache.prefix, 'rb') as h:
            main = h.read()
        off, count = struct.unpack_from('<II', main, 0x1c0)
        for i in range(count):
            addr, _, _, path = struct.unpack_from('<QQQI', main, off + i * 32)
            name = main[path:main.index(b'\0', path)].decode()
            hd = cache.read(addr, 32 + struct.unpack('<I', cache.read(addr + 20, 4))[0])
            self.headers[name] = hd
            self.reexports[name] = [hd[o + struct.unpack_from('<I', hd, o + 8)[0]:].split(b'\0')[0].decode()
                                    for o, c, _ in load_cmds(hd) if c == LC_REEXPORT_DYLIB]
            for sname, va, vs, *_ in segments(hd):
                if vs and sname != '__LINKEDIT':
                    self.ranges.append((va, va + vs, name, sname))
        self.ranges.sort()
        self.starts = [r[0] for r in self.ranges]

    def linkedit(self, name, off, size):
        """Bytes at `off`, as the image's load commands count it, of the __LINKEDIT all images share."""
        le = next(s for s in segments(self.headers[name]) if s[0] == '__LINKEDIT')
        return self.cache.read(le[1] + off - le[3], size) if size else b''

    def owner(self, a):
        i = bisect.bisect_right(self.starts, a) - 1
        if i >= 0 and self.ranges[i][0] <= a < self.ranges[i][1]:
            return self.ranges[i][2], self.ranges[i][3]
        return None, None

    def syms(self, name):
        """sorted [(addr, symbol)] of the image's exports; a resolver's symbol is also at its stub, where calls land."""
        if name not in self.exports:
            hd = self.headers[name]
            base = next(x[1] for x in segments(hd) if x[0] == '__TEXT')
            out = set()
            for o, c, _ in load_cmds(hd):
                if c == LC_DYLD_EXPORTS_TRIE and struct.unpack_from('<I', hd, o + 12)[0]:
                    for at, sym, stub in trie_exports(self.linkedit(name, *struct.unpack_from('<II', hd, o + 8))):
                        out |= {(base + x, sym) for x in (at, stub) if x is not None}
            self.exports[name] = sorted(out)
        return self.exports[name]

    def symbol(self, a):
        """(owner image, symbol, addend) for cache address a, or None."""
        img, seg = self.owner(a)
        if not img:
            return None
        ss = self.syms(img)
        i = bisect.bisect_right(ss, (a, '￿')) - 1
        if i < 0:
            return None
        # prefer the plain name when several symbols share the address
        j = i
        while j > 0 and ss[j - 1][0] == ss[i][0]:
            j -= 1
        cands = [n for v, n in ss[j:i + 1]]
        name = min(cands, key=lambda n: (n.startswith('__'), len(n)))
        addend = a - ss[i][0]
        if addend and seg == '__TEXT' or addend >= 0x10000:
            return None  # mid-function, or nowhere near a symbol: not something an import can express
        return img, name, addend

    def closure(self, name, seen=None):
        seen = seen if seen is not None else set()
        if name in seen or name not in self.reexports:
            return seen
        seen.add(name)
        for r in self.reexports[name]:
            self.closure(r, seen)
        return seen


def sx(v, bits):
    return v - (1 << bits) if v >> (bits - 1) & 1 else v


def adrp_page(w, pc):
    imm = ((w >> 29) & 3) | (((w >> 5) & 0x7ffff) << 2)
    return (pc & ~0xfff) + (sx(imm, 21) << 12)


def enc_adrp(rd, pc, page):
    imm = (page - (pc & ~0xfff)) >> 12
    assert -(1 << 20) <= imm < (1 << 20)
    imm &= (1 << 21) - 1
    return 0x90000000 | ((imm & 3) << 29) | ((imm >> 2) << 5) | rd


def writes_gpr(u, r):
    """Does instruction u write general register r (approximately)?"""
    ls = u & 0x0a000000 == 0x08000000  # loads and stores
    if ls:
        if u >> 26 & 1:  # SIMD/FP register transfer
            return False
        if u & 0x3a000000 == 0x28000000 and u >> 22 & 1 and (u >> 10) & 31 == r:
            return True  # ldp: second register
        return u & 31 == r and bool(u >> 22 & 1) and not (u & 0x3f000000 == 0x08000000 and False)
    if u & 31 != r:
        return False
    if u & 0x7e000000 in (0x34000000, 0x36000000):  # cbz/cbnz, tbz/tbnz read it
        return False
    if u & 0x0e000000 == 0x0e000000:  # SIMD & FP data processing writes a v register...
        return u & 0x5f20fc00 in (0x1e260000, 0x1e2e0000) or u & 0xbfe0fc00 == 0x0e003c00  # ...but fmov/umov to x
    if u & 0xfc000000 in (0x14000000, 0x94000000) or u & 0xff000010 == 0x54000000:
        return False  # branches
    if u & 0xffc00000 == 0xd5000000 and not u >> 21 & 1:
        return False  # msr / hints / barriers
    return True


def island_target(cache, a):
    """Follow a cache stub island at a to its final target (None if a is not an island)."""
    r = {}
    for k in range(6):
        w = struct.unpack('<I', cache.read(a + 4 * k, 4))[0]
        pc = a + 4 * k
        if w & 0x9f000000 == 0x90000000:
            r[w & 31] = adrp_page(w, pc)
        elif w & 0xffc00000 == 0x91000000 and (w >> 5) & 31 in r:
            r[w & 31] = r[(w >> 5) & 31] + ((w >> 10) & 0xfff)
        elif w & 0xffc00000 == 0xf9400000 and (w >> 5) & 31 in r:
            slot = r[(w >> 5) & 31] + ((w >> 10) & 0xfff) * 8
            if not cache.is_ptr(slot):
                return None
            r[w & 31] = cache.decode(cache.u64(slot))[0]
        elif w & 0xfffffc1f == 0xd61f0000 or w & 0xfffff800 == 0xd71f0800 or w & 0xfffffc1f == 0xd61f081f:
            # br / braa / braaz
            return r.get((w >> 5) & 31)
        elif w == 0xd503201f:  # nop
            continue
        else:
            return None
    return None


def cut(cache, idx, name):
    """The image `name` as a file: its segments one after the other, at their cache addresses, and a __LINKEDIT with
    the tables that are its own."""
    hd = idx.headers[name]
    d, out = bytearray(hd), bytearray()

    def put(b, align):
        out.extend(b'\0' * (-len(out) % align))
        out.extend(b)
        return len(out) - len(b)

    for o, c, _ in load_cmds(hd):
        if c != LC_SEGMENT_64:
            continue
        sname, va, _, _, fs = struct.unpack_from('<16sQQQQ', hd, o + 8)
        if sname.rstrip(b'\0') == b'__LINKEDIT':
            le = o
            continue
        at = put(cache.read(va, fs), PAGE)
        struct.pack_into('<Q', d, o + 40, at)
        for s in range(o + 72, o + 72 + 80 * struct.unpack_from('<I', hd, o + 64)[0], 80):
            zerofill = hd[s + 64] in (0x1, 0xc, 0x12)
            struct.pack_into('<I', d, s + 48, 0 if zerofill else at + struct.unpack_from('<Q', hd, s + 32)[0] - va)
    start = put(b'', PAGE)
    for o, c, _ in load_cmds(hd):
        if c == LC_SYMTAB:
            symoff, n, stroff, _ = struct.unpack_from('<IIII', hd, o + 8)
            syms, strs = bytearray(idx.linkedit(name, symoff, n * 16)), bytearray(b'\0')
            for i in range(0, n * 16, 16):  # the string table is the whole cache's
                x, s = struct.unpack_from('<I', syms, i)[0], b''
                while b'\0' not in s:
                    s += idx.linkedit(name, stroff + x + len(s), 256)
                struct.pack_into('<I', syms, i, len(strs))
                strs += s[:s.index(b'\0') + 1]
            struct.pack_into('<IIII', d, o + 8, put(syms, 8), n, put(strs, 8), len(strs))
        elif c == 0xb:  # LC_DYSYMTAB: of its tables only the indirect symbols are used
            off, n = struct.unpack_from('<II', hd, o + 56)
            struct.pack_into('<I', d, o + 56, put(idx.linkedit(name, off, n * 4), 8))
        elif c in (LC_DYLD_EXPORTS_TRIE, 0x26, 0x29):  # exports, function starts, data in code
            off, n = struct.unpack_from('<II', hd, o + 8)
            struct.pack_into('<I', d, o + 8, put(idx.linkedit(name, off, n), 8))
    struct.pack_into('<QQQ', d, le + 32, len(out) - start, start, len(out) - start)
    out[:len(d)] = d
    return out


def analyze(d, cache, idx, log=print):
    segs = segments(d)
    text = next(s for s in segs if s[0] == '__TEXT')
    own = [(s[1], s[1] + s[2]) for s in segs if s[2] and s[0] != '__LINKEDIT']
    inside = lambda a: any(lo <= a < hi for lo, hi in own)

    def foff(a):
        for name, va, vs, fo, fs, _ in segs:
            if va <= a < va + fs:
                return fo + a - va
        return None

    # dependency ordinals; a target's image gets the ordinal of the dependency whose re-export closure has it
    me = None
    deps = []
    for o, c, _ in load_cmds(d):
        nm = d[o + struct.unpack_from('<I', d, o + 8)[0]:].split(b'\0')[0].decode() if c in DYLIB_CMDS | {LC_ID_DYLIB} else None
        if c == LC_ID_DYLIB:
            me = nm
        elif c in DYLIB_CMDS:
            deps.append(nm)
    closures = [idx.closure(n) for n in deps]

    def ordinal(img):
        for i, cl in enumerate(closures):
            if img in cl:
                return i + 1
        return -2  # flat lookup

    problems = []
    imports = {}  # (name, ordinal, addend) -> import index

    import_why = {}

    def imp(target, why):
        target0 = target
        s = idx.symbol(target)
        for _ in range(4):  # an island can land on another image's own stub: follow it
            if s:
                break
            nt = island_target(cache, target)
            if nt is None:
                break
            target = nt
            s = idx.symbol(target)
        if not s:
            problems.append(f'{why}: no symbol for {target:#x} ({idx.owner(target)[0]})')
            return None
        img, name, addend = s
        k = (name, ordinal(img), addend)
        if k not in imports:
            imports[k] = len(imports)
            import_why[k] = (why, hex(target0), hex(target))
        return imports[k]

    # ObjC: the cache moved selector names, class names and method types into libobjc's __OBJC_RO pool, made
    # relative method lists name selectors and types by offset from one cache-wide base, and pooled the
    # objc_msgSend$sel stubs. Strings are copied back into the image (pool), selectors get selrefs.
    opt = next(x for g in segments(idx.headers['/usr/lib/libobjc.A.dylib']) for x in g[5] if x[0] == '__objc_opt_ro')
    sel_base = opt[1] + struct.unpack('<q', cache.read(opt[1] + 40, 8))[0]

    def cstr(a):
        b = b''
        while True:
            c = cache.read(a + len(b), 256)
            if not c:
                return None
            k = c.find(b'\0')
            if k >= 0:
                return b + c[:k]
            b += c

    pool, pool_n = {}, [0]

    def pool_off(sb):
        if sb not in pool:
            pool[sb] = pool_n[0]
            pool_n[0] += len(sb) + 1
        return pool[sb]

    def is_shared_string(t):
        return idx.owner(t)[1] == '__OBJC_RO'

    has_objc = any(x[0] == '__objc_imageinfo' for g in segs for x in g[5])
    selref_of = {}  # selector -> existing selref address in the image
    new_sels = {}  # selector -> new selref index
    deferred = []  # (file offset, kind, field address, payload): words that need the final layout

    protos = {}  # protocol name -> local protocol_t stub index

    def protocol_name(t):
        """Name of the protocol_t at cache address t (mangledName at +8 into the string pool), else None."""
        if not has_objc or not cache.is_ptr(t + 8):
            return None
        n = cache.decode(cache.u64(t + 8))[0]
        return cstr(n) if is_shared_string(n) else None

    # 1. pointers in the image's own data
    fixups = {}  # vmaddr -> ('rebase', target, high8) | ('bind', import index) | ('pool', offset)
    selref_sects = [(x[1], x[1] + x[2]) for g in segs for x in g[5] if x[0] == '__objc_selrefs']
    for name, va, vs, fo, fs, _ in segs:
        if name in ('__TEXT', '__LINKEDIT') or not vs:
            continue
        for loc in cache.ptrs_in(va, va + vs):
            o = foff(loc)
            v = struct.unpack_from('<Q', d, o)[0] if o is not None else cache.u64(loc)
            tgt, high8 = cache.decode(v)
            if inside(tgt):
                fixups[loc] = ('rebase', tgt, high8)
            elif is_shared_string(tgt):
                sb = cstr(tgt)
                fixups[loc] = ('pool', pool_off(sb))
                if any(lo <= loc < hi for lo, hi in selref_sects):
                    selref_of.setdefault(sb, loc)
            else:
                s_ = idx.symbol(tgt)
                pn = None if s_ and s_[2] == 0 else protocol_name(tgt)
                if pn is not None:  # a protocol the cache uniqued into another image: a local stub, remapped by name
                    fixups[loc] = ('proto', pn)
                    protos.setdefault(pn, len(protos))
                    pool_off(pn)
                    continue
                if idx.symbol(tgt) is None and idx.owner(tgt)[0] is None and cache.read(tgt, 8):
                    # a pointer to a slot of the cache's shared GOT (.dylddata, no image owns it): the
                    # slot holds the real target, so point at a local GOT slot bound to that symbol
                    st, _ = cache.decode(cache.u64(tgt))
                    if idx.symbol(st):
                        i = imp(st, f'pointer at {loc:#x} via shared GOT {tgt:#x}')
                        if i is not None:
                            fixups[loc] = ('gotptr', i)
                            continue
                i = imp(tgt, f'pointer at {loc:#x}')
                if i is not None:
                    fixups[loc] = ('bind', i)

    def selref(sb):
        if sb in selref_of:
            return ('old', selref_of[sb])
        new_sels.setdefault(sb, len(new_sels))
        pool_off(sb)
        return ('new', new_sels[sb])

    # relative method lists: direct selector / type offsets from sel_base -> selref / pool string offsets
    nlists = 0
    for g in segs:
        for (sn, sa, sz, so, fl) in g[5]:
            if sn != '__objc_methlist':
                continue
            p = 0
            while p + 8 <= sz:
                flags, cnt = struct.unpack_from('<II', d, so + p)
                es = flags & 0xfffc
                if not flags & 0x80000000 or es != 12 or cnt > 0xffff:
                    if flags == 0:  # alignment padding between lists
                        p += 4
                        continue
                    problems.append(f'method list at {sa + p:#x}: flags {flags:#x} not understood')
                    break
                nlists += 1
                direct, types_base = flags & 0x40000000, flags & 0x20000000
                struct.pack_into('<I', d, so + p, 0x80000000 | es)  # plain relative list, not fixed up
                for k in range(cnt):
                    e = sa + p + 8 + k * es
                    eo = so + p + 8 + k * es
                    nm, ty = struct.unpack_from('<ii', d, eo)
                    if direct:
                        deferred.append((eo, 'mname', e, selref(cstr(sel_base + nm))))
                    tt = sel_base + ty if types_base else e + 4 + ty
                    if types_base or not inside(tt):
                        deferred.append((eo + 4, 'mtypes', e + 4, pool_off(cstr(tt))))
                p += 8 + cnt * es
    for g in segs:
        for (sn, sa, sz, so, fl) in g[5]:
            if sn == '__objc_imageinfo' and sz >= 8:
                f = struct.unpack_from('<I', d, so + 4)[0]
                struct.pack_into('<I', d, so + 4, f & ~0x99)  # not OptimizedByDyld (+closure), no old flags

    # 2. code: island branches and shared-GOT / cross-image adrp references
    stubs = {}  # import -> stub index
    slots = {}  # import -> got slot index
    for fx in fixups.values():
        if fx[0] == 'gotptr':
            slots.setdefault(fx[1], len(slots))
    ostubs = {}  # (selector, import) -> objc stub index
    patches = {}  # file offset -> new word
    code = [(a, a + sz, off) for _, _, _, _, _, ss in segs for (_, a, sz, off, fl) in ss
            if sz and (fl & 0x80000000 or fl & 0x400)]
    branch_sites, adrp_sites = [], []
    for lo, hi, off in code:
        words = struct.unpack_from(f'<{(hi - lo) // 4}I', d, off)
        for k, w in enumerate(words):
            pc = lo + 4 * k
            if w & 0x7c000000 == 0x14000000:  # b / bl
                t = pc + sx(w & 0x3ffffff, 26) * 4
                if not inside(t):
                    branch_sites.append((pc, off + 4 * k, w, t))
            elif w & 0x9f000000 == 0x90000000:
                pg = adrp_page(w, pc)
                if not any(lo2 <= pg + 0xfff and pg < hi2 for lo2, hi2 in own):
                    adrp_sites.append((pc, off + 4 * k, w, pg, words, k, lo, off))

    def pooled_objc_stub(a):
        """A cache-pooled objc_msgSend$sel stub: (selector, msgSend target) or None."""
        r = {}
        for k in range(8):
            w = struct.unpack('<I', cache.read(a + 4 * k, 4))[0]
            pc = a + 4 * k
            if w & 0x9f000000 == 0x90000000:
                r[w & 31] = adrp_page(w, pc)
            elif w & 0xffc00000 == 0x91000000 and (w >> 5) & 31 in r:
                r[w & 31] = r[(w >> 5) & 31] + ((w >> 10) & 0xfff)
            elif w & 0xffc00000 == 0xf9400000 and (w >> 5) & 31 in r:
                slot = r[(w >> 5) & 31] + ((w >> 10) & 0xfff) * 8
                r[w & 31] = cache.decode(cache.u64(slot))[0] if cache.is_ptr(slot) else None
            elif w & 0xfc000000 == 0x14000000:
                t = pc + sx(w & 0x3ffffff, 26) * 4
                break
            elif w & 0xfffffc1f == 0xd61f0000 or w & 0xfffff800 == 0xd71f0800 or w & 0xfffffc1f == 0xd61f081f:
                t = r.get((w >> 5) & 31)
                break
            elif w == 0xd503201f:
                continue
            else:
                return None
        else:
            return None
        if r.get(1) is None or t is None or not is_shared_string(r[1]):
            return None
        return cstr(r[1]), t

    for pc, fo, w, t in branch_sites:
        tgt = island_target(cache, t)
        if tgt is None:
            ps = pooled_objc_stub(t) if has_objc else None
            if ps:
                i = imp(ps[1], f'objc stub {t:#x} for branch at {pc:#x}')
                if i is None:
                    continue
                slots.setdefault(i, len(slots))
                ref = selref(ps[0])
                key = (ps[0], i)
                ostubs.setdefault(key, (len(ostubs), ref))
                patches[fo] = ('obranch', w, pc, key)
                continue
            tgt = t  # a direct branch into another image
        i = imp(tgt, f'branch at {pc:#x}')
        if i is None:
            continue
        stubs.setdefault(i, len(stubs))
        slots.setdefault(i, len(slots))
        patches[fo] = ('branch', w, pc, i)

    # function starts bound the forward scan for an adrp's consumers
    fstarts = []
    for o, c, _ in load_cmds(d):
        if c == 0x26:
            fo_, fs_ = struct.unpack_from('<II', d, o + 8)
            q, a = fo_, text[1]
            while q < fo_ + fs_:
                v, sh = 0, 0
                while True:
                    b = d[q]
                    q += 1
                    v |= (b & 0x7f) << sh
                    sh += 7
                    if not b & 0x80:
                        break
                if not v:
                    break
                a += v
                fstarts.append(a)
    fstarts.sort()

    orphans = []  # adrps with no consumer of their own
    done_adrp = {}  # (function start, register, page) -> patch of an adrp that had consumers

    for pc, fo, w, pg, words, k, lo, off in adrp_sites:
        rn = w & 31
        callee_saved = 19 <= rn <= 28
        nf = bisect.bisect_right(fstarts, pc)
        fend = fstarts[nf] if nf < len(fstarts) else lo + 4 * len(words)
        limit = min(len(words), (fend - lo) // 4, k + (2048 if callee_saved else 24))
        uses = []
        for j in range(k + 1, limit):
            u = words[j]
            upc = lo + 4 * j
            if u & 0xffc00000 == 0xf9400000 and (u >> 5) & 31 == rn:  # ldr x, [xN, #imm]
                slot = pg + ((u >> 10) & 0xfff) * 8
                if cache.is_ptr(slot):
                    tgt = cache.decode(cache.u64(slot))[0]
                elif idx.owner(slot)[0]:
                    tgt = None
                    problems.append(f'ldr at {upc:#x} reads {slot:#x} in {idx.owner(slot)[0]} (not a pointer)')
                else:
                    tgt = None
                    problems.append(f'ldr at {upc:#x} reads unmapped {slot:#x}')
                if tgt is not None:
                    uses.append((off + 4 * j, u, 'ldr', tgt))
                if u & 31 == rn:
                    break
            elif u & 0xffc00000 == 0x91000000 and (u >> 5) & 31 == rn:  # add x, xN, #imm
                a = pg + ((u >> 10) & 0xfff)
                if cache.is_ptr(a):  # address of a shared GOT slot (inline `ldr x16,[x17]; blraa`): keep the add
                    uses.append((off + 4 * j, u, 'addslot', cache.decode(cache.u64(a))[0]))
                elif is_shared_string(a):  # a selector or C string the cache pooled: point at our copy
                    uses.append((off + 4 * j, u, 'addstr', a))
                else:  # address of the target itself: becomes a load of our slot
                    uses.append((off + 4 * j, u, 'add', a))
                if u & 31 == rn:
                    break
            elif (u >> 5) & 31 == rn and u & 0x3b000000 == 0x39000000:  # other load/store off xN
                problems.append(f'access at {upc:#x} through adrp {pc:#x} to {pg:#x} ({idx.owner(pg)[0]})')
            elif writes_gpr(u, rn):
                break  # xN redefined (adrp included)
            if u & 0xfffffc1f == 0xd65f0000:  # ret
                if not callee_saved:
                    break
            elif u & 0xfc000000 in (0x14000000, 0x94000000) and not callee_saved:
                break  # b / bl: a caller-saved register is gone after a call, and b leaves the straight line
        if not uses:
            # loop-hoisted: consumers may sit anywhere in the function. Take them when no other instruction in
            # the function writes the register (restores from the stack and same-page adrps aside).
            fs = fstarts[nf - 1] if nf else lo
            j0, j1 = max(0, (fs - lo) // 4), limit
            clean = True
            for j in range(j0, j1):
                u = words[j]
                if j == k:
                    continue
                if u & 0x9f000000 == 0x90000000 and u & 31 == rn:
                    if adrp_page(u, lo + 4 * j) != pg:
                        clean = False
                    continue
                writes = writes_gpr(u, rn)
                if writes and u & 0x0a000000 == 0x08000000 and (u >> 5) & 31 == 31:
                    writes = False  # restore from the stack (epilogue)
                if writes:
                    clean = False
                    break
            if clean:
                for j in range(j0, j1):
                    u = words[j]
                    if u & 0xffc00000 == 0xf9400000 and (u >> 5) & 31 == rn:
                        slot = pg + ((u >> 10) & 0xfff) * 8
                        if cache.is_ptr(slot):
                            uses.append((off + 4 * j, u, 'ldr', cache.decode(cache.u64(slot))[0]))
                    elif u & 0xffc00000 == 0x91000000 and (u >> 5) & 31 == rn:
                        a = pg + ((u >> 10) & 0xfff)
                        if cache.is_ptr(a):
                            uses.append((off + 4 * j, u, 'addslot', cache.decode(cache.u64(a))[0]))
                        elif is_shared_string(a):
                            uses.append((off + 4 * j, u, 'addstr', a))
                        else:
                            uses.append((off + 4 * j, u, 'add', a))
        if not uses:
            orphans.append((pc, fo, w, pg, rn, fstarts[nf - 1] if nf else lo))
            continue
        strs = [(ufo, u, kind, tgt) for ufo, u, kind, tgt in uses if kind == 'addstr']
        if strs:
            if len(strs) != len(uses) or len({cstr(t) for *_, t in strs}) > 1:
                problems.append(f'adrp at {pc:#x}: mixed string consumers')
                continue
            # the cache turned `adrp; ldr selref` into `adrp; add` of the uniqued selector string: go back to a
            # load from a selref, which libobjc registers at load time
            ref = selref(cstr(strs[0][3]))
            patches[fo] = ('adrpsel', w, pc, ref)
            done_adrp[(fstarts[nf - 1] if nf else lo, rn, pg)] = ('adrpsel', ref)
            for ufo, u, kind, tgt in strs:
                patches[ufo] = ('addsel', u, None, ref)
            continue
        ok = []
        for ufo, u, kind, tgt in uses:
            if inside(tgt):
                problems.append(f'{kind} at {ufo:#x} lands back in the image')
                continue
            i = imp(tgt, f'{kind} via adrp {pc:#x}')
            if i is None:
                continue
            slots.setdefault(i, len(slots))
            ok.append((ufo, u, kind, i))
        if ok:
            pages = {(slots[i] * 8) // PAGE for *_, i in ok}
            if len(pages) > 1:
                problems.append(f'adrp at {pc:#x}: consumers on {len(pages)} GOT pages')
                continue
            patches[fo] = ('adrp', w, pc, ok[0][3])
            done_adrp[(fstarts[nf - 1] if nf else lo, rn, pg)] = ('adrp', ok[0][3])
            for ufo, u, kind, i in ok:
                patches[ufo] = (kind, u, None, i)

    # a loop re-materializing the same page for consumers handled through an earlier adrp: same retarget
    for pc, fo, w, pg, rn, fs in orphans:
        twin = done_adrp.get((fs, rn, pg))
        if twin:
            patches[fo] = (twin[0], w, pc, twin[1])
        else:
            problems.append(f'adrp at {pc:#x} to {pg:#x} ({idx.owner(pg)[0]}): no consumer found')

    # Swift metadata in __TEXT names other images' descriptors by a 32-bit offset to a GOT slot (low bit set where the
    # field may also be direct); the cache pointed those at its shared GOT. They get our slot.
    for sn, sa, sz, so, fl in text[5]:
        if fl & 0x80000400 or sn in ('__cstring', '__unwind_info', '__eh_frame', '__swift5_reflstr'):
            continue
        refs = sn == '__swift5_typeref'  # there an offset follows a control byte (1 to 0x17) at any address
        for p in range(refs, sz - 3, 1 if refs else 4):
            if refs and not 1 <= d[so + p - 1] <= 0x17:
                continue
            t = sa + p + struct.unpack_from('<i', d, so + p)[0]
            slot = t if refs else t & ~1
            if inside(slot) or slot % 8 or idx.owner(slot)[0] or not cache.is_ptr(slot):
                continue
            i = imp(cache.decode(cache.u64(slot))[0], f'offset at {sa + p:#x}')
            if i is not None:
                slots.setdefault(i, len(slots))
                deferred.append((so + p, 'relgot', sa + p, (i, t - slot)))

    # 3. the new segment: [__stubs][__objc_stubs] | page | [__got][__objc_selrefs][__cstring pool]
    xvm = (text[1] + text[2] + PAGE - 1) // PAGE * PAGE
    stub_sz = len(stubs) * STUB_SIZE
    ostub_vm = xvm + stub_sz
    ostub_sz = len(ostubs) * 32
    got_vm = xvm + (stub_sz + ostub_sz + PAGE - 1) // PAGE * PAGE
    got_sz = len(slots) * 8
    sel_vm = got_vm + got_sz
    sel_sz = len(new_sels) * 8
    proto_vm = sel_vm + sel_sz
    proto_sz = len(protos) * PROTO_SIZE
    pool_vm = proto_vm + proto_sz
    end = pool_vm + pool_n[0]
    nxt = min(s[1] for s in segs if s[1] > text[1])
    assert (end + PAGE - 1) // PAGE * PAGE <= nxt, 'no room after __TEXT for the new segment'
    seg = bytearray(end - xvm)
    for sb, o in pool.items():
        seg[pool_vm - xvm + o:pool_vm - xvm + o + len(sb)] = sb
    pool_addr = lambda o: pool_vm + o
    sel_addr = lambda ref: ref[1] if ref[0] == 'old' else sel_vm + ref[1] * 8
    for sb, n in new_sels.items():
        fixups[sel_vm + n * 8] = ('rebase', pool_addr(pool[sb]), 0)
    for pn, n in protos.items():
        a = proto_vm + n * PROTO_SIZE
        struct.pack_into('<II', seg, a - xvm + 64, 72, 0)  # size (through flags), flags
        fixups[a + 8] = ('rebase', pool_addr(pool_off(pn)), 0)
    for loc, fx in list(fixups.items()):
        if fx[0] == 'pool':
            fixups[loc] = ('rebase', pool_addr(fx[1]), 0)
        elif fx[0] == 'proto':
            fixups[loc] = ('rebase', proto_vm + protos[fx[1]] * PROTO_SIZE, 0)
        elif fx[0] == 'gotptr':
            fixups[loc] = ('rebase', got_vm + slots[fx[1]] * 8, 0)
    stub_addr = {}
    for i, n in stubs.items():
        a = xvm + n * STUB_SIZE
        stub_addr[i] = a
        g = got_vm + slots[i] * 8
        struct.pack_into('<III', seg, a - xvm, enc_adrp(16, a, g & ~0xfff), 0xf9400210 | (((g & 0xfff) // 8) << 10), 0xd61f0200)
    ostub_addr = {}
    for (sb, i), (n, ref) in ostubs.items():
        a = ostub_vm + n * 32
        ostub_addr[(sb, i)] = a
        sr = sel_addr(ref)
        g = got_vm + slots[i] * 8
        struct.pack_into('<8I', seg, a - xvm,
                         enc_adrp(1, a, sr & ~0xfff), 0xf9400021 | (((sr & 0xfff) // 8) << 10),
                         enc_adrp(16, a + 8, g & ~0xfff), 0xf9400210 | (((g & 0xfff) // 8) << 10),
                         0xd61f0200, 0xd4200020, 0xd4200020, 0xd4200020)
    for i, n in slots.items():
        fixups[got_vm + n * 8] = ('bind', i)

    words = {}
    for fo, (kind, w, pc, i) in patches.items():
        if kind in ('branch', 'obranch'):
            delta = ((stub_addr[i] if kind == 'branch' else ostub_addr[i]) - pc) // 4
            assert -(1 << 25) <= delta < (1 << 25)
            words[fo] = (w & 0xfc000000) | (delta & 0x3ffffff)
        elif kind == 'adrp':
            words[fo] = enc_adrp(w & 31, pc, (got_vm + slots[i] * 8) & ~0xfff)
        elif kind == 'adrpsel':
            words[fo] = enc_adrp(w & 31, pc, sel_addr(i) & ~0xfff)
        elif kind == 'addsel':
            words[fo] = 0xf9400000 | (((sel_addr(i) & 0xfff) // 8) << 10) | (w & 0x3ff)
        elif kind == 'addslot':
            g = got_vm + slots[i] * 8
            words[fo] = (w & 0xffc003ff) | ((g & 0xfff) << 10)
        else:  # ldr / add -> ldr x(rd), [x(rn), #slot]
            g = got_vm + slots[i] * 8
            words[fo] = 0xf9400000 | (((g & 0xfff) // 8) << 10) | (w & 0x3ff)
    for fo, kind, field, payload in deferred:
        if kind == 'relgot':
            t = got_vm + slots[payload[0]] * 8 + payload[1]
        else:
            t = sel_addr(payload) if kind == 'mname' else pool_addr(payload)
        words[fo] = (t - field) & 0xffffffff

    names = {g[0] for g in segs}
    segname = '__XCACHE'
    if has_objc:  # libobjc only reads __objc_selrefs from __DATA, __DATA_CONST and __DATA_DIRTY
        free = [n for n in ('__DATA_DIRTY', '__DATA', '__DATA_CONST') if n not in names]
        if free:
            segname = free[0]
        elif new_sels:
            problems.append('no free __DATA* segment name for the new selrefs')
    sects = [(n, a, sz, fl, r2) for n, a, sz, fl, r2 in (
        ('__stubs', xvm, stub_sz, 0x80000408, STUB_SIZE),
        ('__objc_stubs', ostub_vm, ostub_sz, 0x80000400, 0),
        ('__got', got_vm, got_sz, 0x6, 0),
        ('__objc_selrefs', sel_vm, sel_sz, 0x10000005, 0),
        ('__objc_const', proto_vm, proto_sz, 0x0, 0),
        ('__cstring', pool_vm, pool_n[0], 0x2, 0),
    ) if sz]
    log(f'uncache: {len(fixups) - len(slots) - len(new_sels)} data pointers, {len(branch_sites)} island branches, '
        f'{len(adrp_sites)} cross-image adrp, {len(imports)} imports, {len(stubs)} stubs, {len(ostubs)} objc stubs, '
        f'{len(slots)} got slots, {nlists} method lists, {len(new_sels)} new selrefs, {len(pool)} strings, '
        f'{len(problems)} problems')
    return {
        'words': words, 'fixups': fixups, 'imports': imports, 'problems': problems, 'why': import_why,
        'xcache': {'name': segname, 'vm': xvm, 'data': bytes(seg), 'sects': sects},
    }
