#!/usr/bin/env python3
"""Port a patch site in the x86_64 dyld shared cache from one build to another.

Old and new caches are given as extracted trees (dsce output: dylibs keep their cache vmaddrs). A site is
(library path inside the tree, vmaddr, expected bytes). The site is located as symbol+offset in the old
dylib, then found in the new dylib: same symbol and offset if the bytes still match, otherwise a unique match
of the surrounding bytes inside the new function, otherwise in the whole new __TEXT. The result is checked
against the real new cache file (file offset = vmaddr - base for the main file's first mapping).

usage: cacheport.py OLDTREE NEWTREE NEWCACHE LIB VMADDR EXPECTHEX [LIB VMADDR EXPECTHEX ...]
"""
import bisect, re, struct, subprocess, sys

BASE = 0x7FF800000000


def segments(path):
    d = open(path, 'rb').read()
    magic, _cpu, _sub, _ft, ncmds, _sz, _fl, _res = struct.unpack('<IiiIIIII', d[:32])
    assert magic == 0xFEEDFACF, hex(magic)
    off, segs = 32, []
    for _ in range(ncmds):
        cmd, size = struct.unpack('<II', d[off:off + 8])
        if cmd == 0x19:
            name = d[off + 8:off + 24].rstrip(b'\0').decode()
            vmaddr, vmsize, fileoff, filesize = struct.unpack('<QQQQ', d[off + 24:off + 56])
            segs.append((name, vmaddr, vmsize, fileoff, filesize))
        off += size
    return d, segs


class Lib:
    def __init__(self, path):
        self.data, self.segs = segments(path)
        syms = []
        out = subprocess.run(['nm', '-n', '-arch', 'x86_64', path], capture_output=True, text=True).stdout
        for line in out.splitlines():
            m = re.match(r'^([0-9a-f]{16}) ([Tt]) (.*)$', line)
            if m:
                syms.append((int(m.group(1), 16), m.group(3)))
        self.addrs = [a for a, _ in syms]
        self.names = [n for _, n in syms]
        self.byname = {}
        for a, n in syms:
            self.byname.setdefault(n, []).append(a)
        t = [s for s in self.segs if s[0] == '__TEXT'][0]
        self.text = (t[1], t[1] + t[2])

    def fo(self, va):
        for _n, vm, vs, fo, fs in self.segs:
            if vm <= va < vm + min(vs, fs):
                return fo + (va - vm)
        raise ValueError(hex(va))

    def read(self, va, n):
        o = self.fo(va)
        return self.data[o:o + n]

    def sym(self, va):
        i = bisect.bisect_right(self.addrs, va) - 1
        if i < 0:
            return None, None, None
        end = self.addrs[i + 1] if i + 1 < len(self.addrs) else self.text[1]
        return self.names[i], self.addrs[i], end

    def find(self, pat, lo, hi):
        o0, o1 = self.fo(lo), self.fo(hi - 1) + 1
        hits, i = [], self.data.find(pat, o0, o1)
        while i != -1 and len(hits) < 3:
            hits.append(i)
            i = self.data.find(pat, i + 1, o1)
        # back to vmaddr
        res = []
        for h in hits:
            for _n, vm, vs, fo, fs in self.segs:
                if fo <= h < fo + fs:
                    res.append(vm + h - fo)
        return res


def port(old, new, va, expect):
    name, start, _end = old.sym(va)
    got = old.read(va, len(expect))
    note = '' if got == expect else f'old bytes {got.hex()} != expect'
    if name and len(new.byname.get(name, [])) == 1:
        nstart = new.byname[name][0]
        cand = nstart + (va - start)
        if new.read(cand, len(expect)) == expect and old.read(va - 16, 32) == new.read(cand - 16, 32):
            return cand, 'symbol', name, note
        nend = new.sym(nstart)[2]
        for k in (48, 32, 24, 16):
            for pre in (k // 2, k // 4, 0, k - len(expect)):
                pat = old.read(va - pre, k)
                h = new.find(pat, nstart, nend)
                if len(h) == 1:
                    return h[0] + pre, f'context{k}-in-func', name, note
    for k in (48, 32, 24):
        pat = old.read(va - k // 2, k)
        h = new.find(pat, *new.text)
        if len(h) == 1:
            return h[0] + k // 2, f'context{k}-global', name, note
    return None, 'fail', name, note


def main(a):
    oldt, newt, cache = a[0], a[1], a[2]
    cf = open(cache, 'rb')
    for i in range(3, len(a), 3):
        lib, va, exp = a[i], int(a[i + 1], 16), bytes.fromhex(a[i + 2])
        old, new = Lib(f'{oldt}/{lib}'), Lib(f'{newt}/{lib}')
        nva, how, name, note = port(old, new, va, exp)
        if nva is None:
            print(f'{va:#x} FAIL ({name}) {note}')
            continue
        off = nva - BASE
        cf.seek(off)
        live = cf.read(len(exp))
        ok = 'ok' if live == exp else f'MISMATCH {live.hex()}'
        print(f'{va:#x} -> {nva:#x} file {off} ({off:#x}) {how} {name} cache:{ok} {note}')


if __name__ == '__main__':
    main(sys.argv[1:])
