#!/usr/bin/env python3
"""python3 -B tools/m27/aot/test_dsc_uncache.py: cuts a dylib out of a small arm64e cache made here."""
import os, struct, tempfile, unittest

import dsc_normalize as norm
import dsc_uncache as unc

BASE = 0x180000000
A, B, OBJC, DATA, GOT = (BASE + x for x in (0x1000, 0x4000, 0x6000, 0x10000, 0x12000))
FUNC = B + 0x800  # _func, the one export of B
LINK = 0x15000  # file offset of the shared __LINKEDIT


def seg(name, va, size, sects=(), off=0):
    s = struct.pack('<II16sQQQQIIII', 0x19, 72 + 80 * len(sects), name, va, size, off, size, 5, 5, len(sects), 0)
    for sn, a, n, flags in sects:
        s += struct.pack('<16s16sQQIIIIIIII', sn, name, a, n, a - BASE, 2, 0, 0, flags, 0, 0, 0)
    return s


def dylib(cmd, name):
    n = name.encode().ljust(40, b'\0')
    return struct.pack('<IIIIII', cmd, 24 + len(n), 24, 0, 0, 0) + n


def image(*cmds):
    return struct.pack('<IIIIIIII', 0xfeedfacf, 0x100000c, 0x80000002, 6, len(cmds), sum(map(len, cmds)), 0, 0) + b''.join(cmds)


def cache():
    m = bytearray(0x18000)

    def put(va, b):
        m[va - BASE:va - BASE + len(b)] = b

    trie = norm.build_trie({b'_func': (0, FUNC - B), b'_other': (0, FUNC - B + 0x40)})
    m[LINK:LINK + len(trie)] = trie
    m[LINK + 0x100:LINK + 0x104] = starts = bytes([0x80, 0x10, 0, 0])  # one function, at 0x800
    link = seg(b'__LINKEDIT', BASE + 0x20000, 0x1000, off=LINK)  # above all else, as in Apple's caches
    exports, none = struct.pack('<IIII', 0x80000033, 16, LINK, len(trie)), struct.pack('<IIII', 0x80000033, 16, 0, 0)
    symtab = struct.pack('<IIIIII', 2, 24, 0, 0, 0, 0)
    put(A, image(
        seg(b'__TEXT', A, 0x1000, [(b'__text', A + 0x800, 8, 0x80000400), (b'__const', A + 0x900, 12, 0), (b'__swift5_typeref', A + 0xa00, 6, 0)]),
        seg(b'__DATA', DATA, 0x10, [(b'__data', DATA, 0x10, 0)]), link, dylib(0xd, '/A'), dylib(0xc, '/B'), symtab, none,
        struct.pack('<IIII', 0x26, 16, LINK + 0x100, len(starts))))
    put(B, image(seg(b'__TEXT', B, 0x1000, [(b'__text', FUNC, 0x80, 0x80000400)]), link, dylib(0xd, '/B'), exports))
    put(OBJC, image(seg(b'__TEXT', OBJC, 0x1000, [(b'__objc_opt_ro', OBJC + 0x800, 0x40, 0)]), link, dylib(0xd, '/usr/lib/libobjc.A.dylib'), none))
    put(A + 0x800, struct.pack('<II', 0x94000000 | (FUNC - A - 0x800) // 4, 0xd65f03c0))  # bl _func; ret
    # __const: an indirect reference (low bit set), one inside the image, a number that is no reference
    put(A + 0x900, struct.pack('<iii', GOT + 1 - (A + 0x900), -4, 7))
    put(A + 0xa00, b'\x02' + struct.pack('<i', GOT - (A + 0xa01)) + b'\0')  # a symbolic reference, not aligned
    # slide info v5 chains: the next pointer's distance in 8 byte steps sits at bit 52
    put(DATA, struct.pack('<QQ', (FUNC + 0x40 - BASE) | (1 << 52), (DATA - BASE) | ((GOT - DATA - 8) // 8 << 52)))
    put(GOT, struct.pack('<Q', FUNC - BASE))
    m[0x14000:0x1401a] = struct.pack('<IIIIQH', 5, 0x4000, 1, 0, BASE, 0)
    m[0:8] = b'dyld_v1 '
    struct.pack_into('<II', m, 0x138, 0x200, 3)
    struct.pack_into('<QQQQQQQ', m, 0x200, BASE, 0x10000, 0, 0, 0, 0, 0)
    struct.pack_into('<QQQQQQQ', m, 0x238, DATA, 0x4000, 0x10000, 0x14000, 0x1a, 0, 0)
    struct.pack_into('<QQQQQQQ', m, 0x270, BASE + 0x20000, 0x1000, LINK, 0, 0, 0, 0)
    struct.pack_into('<II', m, 0x1c0, 0x300, 3)
    for i, (va, name) in enumerate([(A, b'/A'), (B, b'/B'), (OBJC, b'/usr/lib/libobjc.A.dylib')]):
        struct.pack_into('<QQQII', m, 0x300 + i * 32, va, 0, 0, 0x400 + i * 64, 0)
        m[0x400 + i * 64:0x400 + i * 64 + len(name)] = name
    return m


class Cut(unittest.TestCase):
    def test_references_lead_to_slots_of_its_own(self):
        with tempfile.TemporaryDirectory() as t:
            p = os.path.join(t, 'dyld_shared_cache_arm64e')
            with open(p, 'wb') as f:
                f.write(cache())
            c = unc.Cache(p)
            idx = unc.Index(c)
            d = unc.cut(c, idx, '/A')
            r = unc.analyze(d, c, idx, lambda m: None)
            norm.main('/A', os.path.join(t, 'A'), p)
            with open(os.path.join(t, 'A'), 'rb') as f:
                out = f.read()
        self.assertEqual(r['problems'], [])
        self.assertEqual(sorted(r['imports']), [('_func', 1, 0), ('_other', 1, 0)])
        text = next(s for s in unc.segments(out) if s[0] == '__TEXT')
        at = lambda va: struct.unpack_from('<i', out, text[3] + va - A)[0]
        slot = A + 0x900 + at(A + 0x900)
        self.assertEqual(slot & 1, 1)  # still marked as indirect
        self.assertEqual(r['fixups'][slot - 1], ('bind', r['imports'][('_func', 1, 0)]))
        self.assertEqual(A + 0xa01 + at(A + 0xa01), slot - 1)
        self.assertEqual((at(A + 0x904), at(A + 0x908)), (-4, 7))
        self.assertEqual(r['fixups'][DATA], ('bind', r['imports'][('_other', 1, 0)]))
        self.assertEqual(r['fixups'][DATA + 8], ('rebase', DATA, 0))
        stub = A + 0x800 + (at(A + 0x800) & 0x3ffffff) * 4
        self.assertEqual(stub, r['xcache']['vm'])

    def test_trie(self):
        want = {b'_a': (0, 8), b'_ab': (0, 0x4000), b'_b': (4, 12)}
        got = unc.trie_exports(norm.build_trie(want))
        self.assertEqual(sorted(got), sorted((at, n.decode(), None) for n, (_, at) in want.items()))


if __name__ == '__main__':
    unittest.main()
