#!/usr/bin/env python3
"""List the variadic Objective-C methods of an x86_64 dyld shared cache that arm64 programs may send and that no table of
m27aot names. @encode does not say that a method is variadic, so a missing one was a plain call without its arguments
(revisiond died in +[PQLFormatInjection formatInjection:]). Every x86_64 function that reads its variadic part saves
xmm0-xmm7 at its start, behind `test al, al`: the runtime (variadic_code in rt/aot_abi.c) and this script look for just
that. Nothing of the code is printed.

usage: find_objc_variadics.py CACHE [DIR_OF_PROGRAMS]     CACHE: .../dyld_shared_cache_x86_64
output: image, class, method, @encode, how the calls went before (sdk = by selector, class = by class, maybe = "...format:",
none), programs that have the selector"""
import bisect, collections, glob, mmap, os, re, struct, sys

here = os.path.dirname(os.path.abspath(__file__))
WINDOW = 256
NOIMM = {0x89, 0x8b, 0x8d, 0x88, 0x8a, 0x31, 0x63, 0x85}


def variadic(b):
    """Does the x86_64 function whose code is b save xmm0-xmm7 for a va_list? The same walk as variadic_code() of
    rt/aot_abi.c: over the pushes, moves and stack adjustments of a prologue to `test al, al; je` and then the first save;
    any other instruction (a call, a jump, a return) says no."""
    i, tested = 0, False
    while i + 12 < len(b):
        if b[i:i + 3] == b"\x84\xc0\x74" or b[i:i + 4] == b"\x84\xc0\x0f\x84":
            i += 4 if b[i + 2] == 0x74 else 8
            tested = True
            continue
        if tested and b[i:i + 2] == b"\x0f\x29":
            return True
        if b[i:i + 4] == b"\xf3\x0f\x1e\xfa":
            i += 4
            continue
        if b[i] in (0x66, 0xf2, 0xf3):
            i += 1
        wide = False
        if b[i] & 0xf0 == 0x40:
            wide = bool(b[i] & 8)
            i += 1
        op = b[i]
        i += 1
        if op & 0xf8 == 0x50:
            continue
        if op & 0xf8 == 0xb8 and not wide:
            i += 4
            continue
        if op == 0x0f and b[i] in (0x10, 0x11, 0x1f, 0x28, 0x29, 0x57, 0x6f, 0x7e, 0x7f, 0xd6):
            op = 0x89
            i += 1
        imm = {0x83: 1, 0x81: 4, 0xc7: 4}.get(op, 0)
        if not imm and op not in NOIMM:
            return False
        mod, rm = b[i] >> 6, b[i] & 7
        i += 1
        if mod != 3:
            if rm == 4:
                if mod == 0 and b[i] & 7 == 5:
                    mod = 2
                i += 1
            i += 4 if mod == 2 or (mod == 0 and rm == 5) else mod
        i += imm
    return False


class Cache:
    def __init__(self, path):
        self.maps = []
        for f in [path] + sorted(glob.glob(path + ".[0-9]*")):
            m = mmap.mmap(os.open(f, os.O_RDONLY), 0, prot=mmap.PROT_READ)
            if f == path:
                self.main = m
            o, c = struct.unpack_from("<II", m, 0x138)
            for i in range(c):
                a, s, fo, so, ss = struct.unpack_from("<QQQQQ", m, o + i * 56)
                mask, add = 0, 0
                if ss:
                    assert struct.unpack_from("<I", m, so)[0] == 2, "slide info version"
                    mask, add = struct.unpack_from("<QQ", m, so + 24)
                self.maps.append((a, a + s, m, fo, ~mask, add))
        self.maps.sort(key=lambda m: m[0])
        self.starts = [m[0] for m in self.maps]
        self.base = self.maps[0][0]
        opt = self.base + struct.unpack_from("<Q", self.main, 0x1d0)[0]
        self.sel_base = self.base + struct.unpack("<Q", self.read(opt + 48, 8))[0]

    def at(self, a):
        i = bisect.bisect_right(self.starts, a) - 1
        if i < 0 or a >= self.maps[i][1]:
            return None
        return self.maps[i]

    def read(self, a, n):
        m = self.at(a)
        return m[2][m[3] + a - m[0]:m[3] + a - m[0] + n] if m else b""

    def ptr(self, a):
        m = self.at(a)
        if not m:
            return 0
        v = struct.unpack_from("<Q", m[2], m[3] + a - m[0])[0] & m[4]
        return v + m[5] if v else 0

    def cstr(self, a):
        m = self.at(a)
        if not m:
            return "?"
        o = m[3] + a - m[0]
        return m[2][o:m[2].find(b"\0", o)].decode("utf-8", "replace")

    def images(self):
        o, n = struct.unpack_from("<II", self.main, 0x1c0)
        for i in range(n):
            a, _, _, p = struct.unpack_from("<QQQI", self.main, o + i * 32)
            yield a, self.main[p:self.main.find(b"\0", p)].decode()

    def sections(self, a):
        n = struct.unpack("<I", self.read(a + 16, 4))[0]
        p, out = a + 32, collections.defaultdict(list)
        for _ in range(n):
            c, s = struct.unpack("<II", self.read(p, 8))
            if c == 0x19:
                for k in range(struct.unpack("<I", self.read(p + 64, 4))[0]):
                    sn, _, sa, sz = struct.unpack("<16s16sQQ", self.read(p + 72 + 80 * k, 48))
                    out[sn.rstrip(b"\0").decode()].append((sa, sz))
            p += s
        return out

    def methods(self, a):
        if not a:
            return
        if a & 1:  # the class's own list and those of its categories: count, then (image, 48-bit offset)
            a &= ~1
            es, n = struct.unpack("<II", self.read(a, 8))
            for k in range(n):
                v = struct.unpack("<q", self.read(a + 8 + 8 * k, 8))[0]
                yield from self.methods(a + 8 + 8 * k + (v >> 16))
            return
        fl, n = struct.unpack("<II", self.read(a, 8))
        for k in range(n):
            if fl & 0x80000000:
                e = a + 8 + 12 * k
                s, t, i = struct.unpack("<iii", self.read(e, 12))
                sel = self.sel_base + s if fl & 0x40000000 else self.ptr(e + s)
                yield self.cstr(sel), self.cstr(self.sel_base + t if fl & 0x20000000 else e + 4 + t), e + 8 + i
            else:
                e = a + 8 + (fl & 0xfffc) * k
                yield self.cstr(self.ptr(e)), self.cstr(self.ptr(e + 8)), self.ptr(e + 16)


def program_selectors(root):
    """selector -> programs, from the __objc_methname sections"""
    out = collections.defaultdict(set)
    for d, _, fs in os.walk(root):
        for f in fs:
            p = os.path.join(d, f)
            if os.path.islink(p):
                continue
            b = open(p, "rb").read()
            if b[:4] == b"\xca\xfe\xba\xbe":
                for i in range(struct.unpack_from(">I", b, 4)[0]):
                    ct, _, o, s, _ = struct.unpack_from(">5I", b, 8 + 20 * i)
                    if ct == 0x100000c:
                        b = b[o:o + s]
                        break
            if b[:4] != b"\xcf\xfa\xed\xfe" or struct.unpack_from("<I", b, 4)[0] != 0x100000c:
                continue
            p, n = 32, struct.unpack_from("<I", b, 16)[0]
            for _ in range(n):
                c, s = struct.unpack_from("<II", b, p)
                if c == 0x19:
                    for k in range(struct.unpack_from("<I", b, p + 64)[0]):
                        sn, _, _, sz, so = struct.unpack_from("<16s16sQQI", b, p + 72 + 80 * k)
                        if sn.rstrip(b"\0") == b"__objc_methname":
                            for x in b[so:so + sz].split(b"\0"):
                                out[x.decode("utf-8", "replace")].add(f)
                p += s
    return out


def main():
    db = open(os.path.join(here, "src", "variadic_db.rs")).read()
    sdk = set(re.findall(r'\("([^"]+)"', db[db.index("OBJC_VARIADIC"):db.index("C_TAKES_VA_LIST")]))
    rt = open(os.path.join(here, "rt", "aot_abi.c")).read()
    by_class = set(re.findall(r'\{ "(\w+)", \{ "([\w:]+)"', rt))
    c = Cache(sys.argv[1])
    used = program_selectors(sys.argv[2]) if len(sys.argv) > 2 else None
    seen, total, rows = set(), 0, []
    for base, path in c.images():
        secs = c.sections(base)
        lists = []
        for sa, sz in secs["__objc_classlist"]:
            for k in range(sz // 8):
                cls = c.ptr(sa + 8 * k)
                for sign, x in (("-", cls), ("+", c.ptr(cls))):
                    ro = c.ptr(x + 32) & ~7
                    name = c.cstr(c.ptr(ro + 24))
                    v = struct.unpack("<Q", c.read(ro + 32, 8))[0]
                    lists.append((sign, name, c.ptr(ro + 32) if v else 0))
        for sa, sz in secs["__objc_catlist"]:
            for k in range(sz // 8):
                cat = c.ptr(sa + 8 * k)
                cls = c.ptr(cat + 8)
                name = c.cstr(c.ptr((c.ptr(cls + 32) & ~7) + 24)) if cls else "?"
                lists += [("-", name, c.ptr(cat + 16)), ("+", name, c.ptr(cat + 24))]
        for sign, name, ml in lists:
            for sel, enc, imp in c.methods(ml):
                if (sign, name, sel, imp) in seen:
                    continue
                seen.add((sign, name, sel, imp))
                total += 1
                if os.environ.get("MISSED") and sel in sdk and not variadic(c.read(imp, WINDOW)):
                    print("MISSED", path, f"{sign}[{name} {sel}]", bool(re.search(rb"\x84\xc0(\x74|\x0f\x84)", c.read(imp, WINDOW))), sep="\t")
                if variadic(c.read(imp, WINDOW)):
                    how = ("class" if (name, sel) in by_class else "sdk" if sel in sdk
                           else "maybe" if re.search(r"[fF]ormat:$", sel) else "none")
                    rows.append((path, f"{sign}[{name} {sel}]", sel, enc, how))
    n = collections.Counter()
    for path, m, sel, enc, how in sorted(rows):
        who = sorted(used.get(sel, ())) if used is not None else []
        n[how, bool(who)] += 1
        if used is None or who:
            print("\t".join((path, m, enc, how, str(len(who)), ",".join(who[:8]))))
    print(f"{total} methods, {len(rows)} variadic; (how, selector in a program): {dict(n)}", file=sys.stderr)


if __name__ == "__main__":
    main()
