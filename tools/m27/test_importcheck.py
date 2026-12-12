"""Tests for importcheck.py and the dylib/bind helpers of machox.py. Everything is built in memory (a few hand-made
Mach-O files and a one-file dyld cache), so it runs anywhere with no Apple tools:  cd tools/m27 && python3 -m unittest test_importcheck"""
import os, random, struct, tempfile, unittest

import importcheck as ic
import machox as mx

CPU_X86_64 = 0x01000007
BASE = 0x7FF800000000


def uleb(v):
    out = bytearray()
    while True:
        b = v & 0x7F
        v >>= 7
        out.append(b | (0x80 if v else 0))
        if not v:
            return bytes(out)


def build_trie(entries):
    """export trie of {name bytes: terminal info bytes}: a radix tree, offsets settled by iterating (ulebs vary)"""
    def node(items):  # items: [(rest of name, info)]
        term = next((i for r, i in items if not r), None)
        kids = {}
        for r, i in items:
            if r:
                kids.setdefault(r[:1], []).append((r, i))
        out = []
        for _c, group in sorted(kids.items()):
            common = group[0][0]
            for r, _ in group:
                while not r.startswith(common):
                    common = common[:-1]
            out.append((common, node([(r[len(common):], i) for r, i in group])))
        return [term, out]

    def flat(n, acc):
        acc.append(n)
        for _l, k in n[1]:
            flat(k, acc)
        return acc

    root = node(list(entries.items()))
    nodes = flat(root, [])
    off = {id(n): 0 for n in nodes}
    while True:  # a node's offset moves the ulebs that point at it, so settle by iterating
        pos, new = 0, {}
        for n in nodes:
            new[id(n)] = pos
            pos += len(ser(n, off))
        if new == off:
            return b''.join(ser(n, off) for n in nodes)
        off = new


def ser(n, off):
    term, kids = n
    b = (uleb(len(term)) + term) if term is not None else b'\0'
    b += bytes([len(kids)])
    for label, k in kids:
        b += label + b'\0' + uleb(off[id(k)])
    return b


def sym_info(addr=0x1000):
    return uleb(0) + uleb(addr)


def reexport_info(ordinal, name=b''):
    return uleb(8) + uleb(ordinal) + name + b'\0'


def dylib_cmd(cmd, name):
    nm = name.encode() + b'\0'
    nm += b'\0' * (-(24 + len(nm)) % 8)
    return struct.pack('<IIIIII', cmd, 24 + len(nm), 24, 2, 0x10000, 0x10000) + nm


def macho(filetype, deps=(), imports=None, opcodes=None, extra_cmds=(), tail=b''):
    """thin x86_64 Mach-O: dylib load commands, then chained fixups (format 1) for `imports` [(name, ordinal, weak)] or
    a LC_DYLD_INFO_ONLY whose bind stream is `opcodes`"""
    cmds = [dylib_cmd(c, n) for c, n in deps] + list(extra_cmds)
    fixed = sum(len(c) for c in cmds) + (16 if imports is not None else 48 if opcodes is not None else 0)
    data = b''
    if imports is not None:
        dataoff = 32 + fixed
        names = b'\0'
        offs = []
        for n, _o, _w in imports:
            offs.append(len(names))
            names += n.encode() + b'\0'
        imp_off = 36
        sym_off = imp_off + 4 * len(imports)
        data = struct.pack('<7I', 0, 32, imp_off, sym_off, len(imports), 1, 0) + b'\0' * 4 + struct.pack('<I', 0)
        for (n, o, w), no in zip(imports, offs):
            data += struct.pack('<I', (o & 0xFF) | (w << 8) | (no << 9))
        data += names
        cmds.append(struct.pack('<IIII', mx.LC_DYLD_CHAINED_FIXUPS, 16, dataoff, len(data)))
    elif opcodes is not None:
        dataoff = 32 + fixed
        cmds.append(struct.pack('<II10I', mx.LC_DYLD_INFO_ONLY, 48, 0, 0, dataoff, len(opcodes), 0, 0, 0, 0, 0, 0))
        data = opcodes
    body = b''.join(cmds)
    return struct.pack('<IiiIIIII', mx.MH_MAGIC_64, CPU_X86_64, 3, filetype, len(cmds), len(body), 0, 0) + body + data + tail


def make_cache(d, libs):
    """one-file dyld cache in `d` holding {install name: (deps [(cmd, name)], exports {bytes: info})}"""
    blobs, images = [], []
    pos = 0x1000
    imgtab = 0x100
    paths = 0x300 + 32 * len(libs)
    body = bytearray(0x1000)
    pathbytes = b''
    for i, (path, (deps, exports)) in enumerate(sorted(libs.items())):
        trie = build_trie(exports)
        # layout in the file: [header + commands][trie]; the image's own __LINKEDIT is the trie
        cmds = [dylib_cmd(c, n) for c, n in deps]
        nseg = 72
        hdr_len = 32 + nseg + 16 + sum(len(c) for c in cmds)
        trie_off = pos + ((hdr_len + 15) // 16) * 16
        seg = struct.pack('<II16sQQQQiiII', 0x19, nseg, b'__LINKEDIT', BASE + trie_off, len(trie), trie_off, len(trie), 1, 1, 0, 0)
        et = struct.pack('<IIII', 0x80000033, 16, trie_off, len(trie))
        cl = [seg, et] + cmds
        img = struct.pack('<IiiIIIII', mx.MH_MAGIC_64, CPU_X86_64, 3, mx.MH_DYLIB, len(cl), sum(len(c) for c in cl), 0, 0) + b''.join(cl)
        blob = img + b'\0' * (trie_off - pos - len(img)) + trie
        body += b'\0' * (pos - len(body))
        body += blob
        images.append((BASE + pos, len(pathbytes)))
        pathbytes += path.encode() + b'\0'
        pos = (len(body) + 0xFFF) & ~0xFFF
    body += b'\0' * (pos - len(body))
    paths_off = len(body)
    body += pathbytes
    hdr = bytearray(0x1000)
    hdr[:16] = b'dyld_v1  x86_64\0'
    struct.pack_into('<IIII', hdr, 0x10, 0x100, 1, 0x140, len(images))
    struct.pack_into('<QQQII', hdr, 0x100, BASE, len(body), 0, 5, 5)
    for i, (addr, po) in enumerate(images):
        struct.pack_into('<QQQII', hdr, 0x140 + 32 * i, addr, 0, 0, paths_off + po, 0)
    body[:0x1000] = hdr
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, 'dyld_shared_cache_x86_64'), 'wb') as f:
        f.write(body)


LIBS = {
    '/lib/libA.dylib': ([], {b'_a1': sym_info(), b'_a2': sym_info(), b'_a1x': sym_info(), b'_both': sym_info()}),
    '/lib/libC.dylib': ([], {b'_same': sym_info()}),
    '/lib/libB.dylib': ([(mx.LC_REEXPORT_DYLIB, '/lib/libA.dylib'), (mx.LC_LOAD_DYLIB, '/lib/libC.dylib'), (mx.LC_LOAD_DYLIB, '/lib/libOut.dylib')],
                        {b'_b1': sym_info(), b'_renamed': reexport_info(1, b'_a2'), b'_same': reexport_info(2),
                         b'_viaOut': reexport_info(3)}),
}


class Trie(unittest.TestCase):
    def test_lookup_matches_the_entries(self):
        rnd = random.Random(7)
        names = {('_' + ''.join(rnd.choice('abc') for _ in range(rnd.randint(1, 7)))).encode() for _ in range(300)}
        trie = build_trie({n: sym_info(i) for i, n in enumerate(sorted(names))})
        for n in names:
            self.assertIsNotNone(ic.trie_lookup(trie, 0, len(trie), n), n)
        absent = {('_' + ''.join(rnd.choice('abcd') for _ in range(rnd.randint(1, 8)))).encode() for _ in range(300)} - names
        for n in absent:
            self.assertIsNone(ic.trie_lookup(trie, 0, len(trie), n), n)

    def test_reexport_info(self):
        t = build_trie({b'_x': reexport_info(3, b'_y'), b'_xz': sym_info()})
        self.assertEqual(ic.trie_lookup(t, 0, len(t), b'_x'), (8, 3, '_y'))
        self.assertEqual(ic.trie_lookup(t, 0, len(t), b'_xz')[0], 0)
        self.assertIsNone(ic.trie_lookup(t, 0, len(t), b'_'))


class Cache(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        make_cache(self.tmp.name, LIBS)
        self.cache = ic.DyldCache(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_images(self):
        self.assertEqual(sorted(self.cache.images), sorted(LIBS))
        self.assertTrue(self.cache.has_image('/lib/libA.dylib'))
        self.assertFalse(self.cache.has_image('/lib/libOut.dylib'))

    def test_exports(self):
        e = self.cache.exports
        self.assertTrue(e('/lib/libA.dylib', '_a1'))
        self.assertTrue(e('/lib/libA.dylib', '_a1x'))
        self.assertFalse(e('/lib/libA.dylib', '_a'))
        self.assertFalse(e('/lib/libA.dylib', '_zzz'))
        self.assertTrue(e('/lib/libB.dylib', '_b1'))
        self.assertTrue(e('/lib/libB.dylib', '_a2'), 'libB re-exports libA')
        self.assertTrue(e('/lib/libB.dylib', '_renamed'), 'a symbol re-exported under another name')
        self.assertTrue(e('/lib/libB.dylib', '_same'))
        self.assertFalse(e('/lib/libB.dylib', '_zzz'))
        self.assertIsNone(e('/lib/libOut.dylib', '_a1'), 'not in the cache: cannot tell')
        self.assertIsNone(e('/lib/libB.dylib', '_viaOut'), 'the re-export leaves the cache: cannot tell')


class MachO(unittest.TestCase):
    DEPS = [(mx.LC_LOAD_DYLIB, '/lib/libA.dylib'), (mx.LC_LOAD_WEAK_DYLIB, '/lib/libW.dylib'), (mx.LC_LOAD_DYLIB, '/lib/libGone.dylib')]

    def test_dylibs_and_chained_imports(self):
        t = macho(mx.MH_EXECUTE, self.DEPS, [('_a', 1, False), ('_w', 2, True), ('_g', 3, False), ('_flat', 0xFE, False), ('_main', 0xFF, False)])
        self.assertEqual(mx.dylibs(t), self.DEPS)
        self.assertEqual(mx.bind_imports(t), [('_a', 1, False), ('_w', 2, True), ('_g', 3, False), ('_flat', -2, False), ('_main', -1, False)])
        self.assertEqual(mx.filetype(t), mx.MH_EXECUTE)

    def test_bind_opcodes(self):
        ops = (bytes([0x11]) + bytes([0x40]) + b'_op1\0' + bytes([0x90]) + bytes([0x20, 3]) + bytes([0x41]) + b'_op2\0' + bytes([0x90, 0x00])
               + bytes([0x3F]) + bytes([0x40]) + b'_flat\0' + bytes([0x90, 0x00]))
        t = macho(mx.MH_DYLIB, self.DEPS, opcodes=ops)
        self.assertEqual(mx.bind_imports(t), [('_op1', 1, False), ('_op2', 3, True), ('_flat', -1, False)])

    def test_chained_fixups_win_over_a_stale_dyld_info(self):
        stale = bytes([0x11, 0x40]) + b'_stale\0' + bytes([0x90, 0x00])
        info = lambda off: struct.pack('<II10I', mx.LC_DYLD_INFO_ONLY, 48, 0, 0, off, len(stale), 0, 0, 0, 0, 0, 0)
        t = macho(mx.MH_EXECUTE, self.DEPS, [('_a', 1, False)], extra_cmds=[info(0)])
        t = macho(mx.MH_EXECUTE, self.DEPS, [('_a', 1, False)], extra_cmds=[info(len(t))], tail=stale)
        self.assertEqual(mx.bind_imports(t), [('_a', 1, False)])
        self.assertEqual(mx.bind_imports(t.replace(struct.pack('<I', mx.LC_DYLD_CHAINED_FIXUPS), struct.pack('<I', 0x7FFF0001))),
                         [('_stale', 1, False)], 'without chained fixups the opcodes count')

    def test_weaken_dylibs(self):
        t = macho(mx.MH_EXECUTE, self.DEPS, [('_g', 3, False)])
        new, n = mx.weaken_dylibs(t, {'/lib/libGone.dylib', '/lib/libW.dylib'})
        self.assertEqual(n, 1, 'the weak one stays as it is')
        self.assertEqual(mx.dylibs(new), self.DEPS[:2] + [(mx.LC_LOAD_WEAK_DYLIB, '/lib/libGone.dylib')])
        self.assertEqual(len(new), len(t))


class FakeShipped:
    def __init__(self, present):
        self.p = present

    def present(self, path):
        return self.p.get(path)


class Plan(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        make_cache(self.tmp.name, LIBS)
        self.cache = ic.DyldCache(self.tmp.name)
        self.deps = [(mx.LC_LOAD_DYLIB, '/lib/libA.dylib'), (mx.LC_LOAD_DYLIB, '/lib/libGone.dylib'), (mx.LC_LOAD_WEAK_DYLIB, '/lib/libW.dylib'),
                     (mx.LC_REEXPORT_DYLIB, '/lib/libRe.dylib'), (mx.LC_LOAD_DYLIB, '/lib/libB.dylib'), (mx.LC_LOAD_DYLIB, '@rpath/libR.dylib')]
        self.ship = FakeShipped({'/lib/libA.dylib': True, '/lib/libB.dylib': True, '/lib/libGone.dylib': False, '/lib/libW.dylib': False,
                                 '/lib/libRe.dylib': False, '@rpath/libR.dylib': None})
        self.signed = []
        self.chk = ic.Checker(self.cache, self.ship, lambda orig, new, name: (self.signed.append((orig, new, name)), new + b'SIGNED')[1])
        self.t = macho(mx.MH_EXECUTE, self.deps, [
            ('_a1', 1, False), ('_zzz', 1, False), ('_zweak', 1, True),   # libA: present, missing, missing but already weak
            ('_g1', 2, False), ('_g2', 2, True),                           # libGone: gone
            ('_w1', 3, False),                                             # libW: weak-linked and gone
            ('_re1', 4, False),                                            # libRe: re-export that is gone, cannot be weak
            ('_a2', 5, False), ('_nope', 5, False),                        # libB re-exports libA
            ('_r', 6, False), ('_flat', 0xFE, False), ('_self', 0, False),
        ])

    def tearDown(self):
        self.tmp.cleanup()

    def test_plan(self):
        libs, syms, stuck = self.chk.plan(self.t)
        self.assertEqual(libs, ['/lib/libGone.dylib'])
        self.assertEqual(stuck, ['/lib/libRe.dylib'])
        self.assertEqual(sorted(syms), sorted([('_zzz', '/lib/libA.dylib'), ('_g1', '/lib/libGone.dylib'), ('_w1', '/lib/libW.dylib'),
                                               ('_nope', '/lib/libB.dylib')]))

    def test_other_file_types_are_left_alone(self):
        kext = macho(11, self.deps, [('_zzz', 1, False)])
        self.assertEqual(self.chk.plan(kext), ([], [], []))

    def test_fix(self):
        out, notes = self.chk.fix('usr/libexec/thing', self.t)
        self.assertTrue(out.endswith(b'SIGNED'))
        self.assertEqual(self.signed[0][0], self.t, 'the identity is read from the original bytes')
        self.assertEqual(self.signed[0][2], 'thing')
        new = out[:-6]
        self.assertEqual(dict((n, w) for n, _o, w in mx.bind_imports(new)), {
            '_a1': False, '_zzz': True, '_zweak': True, '_g1': True, '_g2': True, '_w1': True, '_re1': False, '_a2': False, '_nope': True,
            '_r': False, '_flat': False, '_self': False})
        self.assertEqual(mx.dylibs(new)[1], (mx.LC_LOAD_WEAK_DYLIB, '/lib/libGone.dylib'))
        self.assertEqual(mx.dylibs(new)[3], (mx.LC_REEXPORT_DYLIB, '/lib/libRe.dylib'))
        self.assertIn('weakdylib usr/libexec/thing /lib/libGone.dylib', notes)
        self.assertIn('weakimport usr/libexec/thing /lib/libA.dylib _zzz', notes)
        self.assertIn('unfixable usr/libexec/thing /lib/libRe.dylib', notes)

    def test_nothing_missing_is_not_touched_or_signed(self):
        t = macho(mx.MH_DYLIB, self.deps[:1], [('_a1', 1, False), ('_both', 1, False)])
        out, notes = self.chk.fix('x', t)
        self.assertIs(out, t)
        self.assertEqual((notes, self.signed), ([], []))

    def test_a_second_pass_changes_nothing(self):
        out, _ = self.chk.fix('x', self.t)
        again, notes = self.chk.fix('x', out[:-6])
        self.assertEqual([n for n in notes if n.startswith('weak')], [])


class RegisterArgumentEntryPoints(unittest.TestCase):
    """The arm64 libobjc and libswiftCore export objc_release_x8, swift_retain_x19 ... (the plain function with the object in
    xN) and no x86_64 cache has them. m27aot (bridge.rs reg_arg) calls the plain function for them and points the GOT binds
    at definitions of its own, so a current build has no such import. importcheck has no exemption for the names on
    purpose: a strong bind to a name the cache lacks stops dyld from launching the binary, so a build that still has one
    (an older m27aot) must be weakened like any other import, and the fix stays in m27aot."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        make_cache(self.tmp.name, {
            '/usr/lib/libobjc.A.dylib': ([], {b'_objc_release': sym_info(), b'_objc_retain': sym_info()}),
            '/usr/lib/swift/libswiftCore.dylib': ([], {b'_swift_release': sym_info(), b'_swift_retain': sym_info()}),
        })
        self.deps = [(mx.LC_LOAD_DYLIB, '/usr/lib/libobjc.A.dylib'), (mx.LC_LOAD_DYLIB, '/usr/lib/swift/libswiftCore.dylib')]
        ship = FakeShipped({d[1]: True for d in self.deps})
        self.chk = ic.Checker(ic.DyldCache(self.tmp.name), ship, lambda orig, new, name: new)

    def tearDown(self):
        self.tmp.cleanup()

    def test_a_current_build_binds_only_the_plain_functions(self):
        t = macho(mx.MH_EXECUTE, self.deps, [('_objc_release', 1, False), ('_objc_retain', 1, False), ('_swift_release', 2, False),
                                              ('_swift_retain', 0xFE, False)])
        self.assertEqual(self.chk.plan(t), ([], [], []))
        out, notes = self.chk.fix('System/Applications/Books.app/Contents/MacOS/Books', t)
        self.assertIs(out, t)
        self.assertEqual(notes, [])

    def test_an_older_build_with_the_entry_points_is_weakened(self):
        t = macho(mx.MH_EXECUTE, self.deps, [('_objc_release_x8', 1, False), ('_objc_retain_x28', 1, False), ('_swift_release_x19', 2, False),
                                              ('_swift_retain_x1', 2, False), ('_objc_release', 1, False)])
        _libs, syms, _stuck = self.chk.plan(t)
        self.assertEqual(sorted(syms), [('_objc_release_x8', '/usr/lib/libobjc.A.dylib'), ('_objc_retain_x28', '/usr/lib/libobjc.A.dylib'),
                                        ('_swift_release_x19', '/usr/lib/swift/libswiftCore.dylib'),
                                        ('_swift_retain_x1', '/usr/lib/swift/libswiftCore.dylib')])


class ShippedFiles(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = self.tmp.name
        self.cache = type('C', (), {'has_image': lambda s, p: p in ('/System/Library/Frameworks/F.framework/Versions/A/F', '/usr/lib/libc.dylib')})()

    def tearDown(self):
        self.tmp.cleanup()

    def put(self, rel, data=b'', link=None):
        p = os.path.join(self.root, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        if link:
            os.symlink(link, p)
        else:
            with open(p, 'wb') as f:
                f.write(data)

    def test_present(self):
        x86 = macho(mx.MH_DYLIB)
        arm = bytearray(macho(mx.MH_DYLIB))
        struct.pack_into('<i', arm, 4, 0x0100000C)
        self.put('usr/lib/libx86.dylib', x86)
        self.put('usr/lib/libarm.dylib', bytes(arm))
        self.put('usr/lib/libx.dylib', link='libx86.dylib')
        self.put('usr/lib/libtext.dylib', b'not a mach-o')
        self.put('System/Library/Frameworks/F.framework/Versions/A/Resources/x', b'0')
        os.symlink('A', os.path.join(self.root, 'System/Library/Frameworks/F.framework/Versions/Current'))
        os.symlink('/usr/lib/libc.dylib', os.path.join(self.root, 'usr/lib/libabs.dylib'))
        s = ic.Shipped([self.root], {'usr/lib/libaot.dylib'}, self.cache)
        self.assertTrue(s.present('/usr/lib/libx86.dylib'))
        self.assertTrue(s.present('/usr/lib/libx.dylib'), 'a symlink to a shipped file')
        self.assertFalse(s.present('/usr/lib/libarm.dylib'), 'arm-only files are dropped from the root')
        self.assertFalse(s.present('/usr/lib/libtext.dylib'))
        self.assertFalse(s.present('/usr/lib/libmissing.dylib'))
        self.assertTrue(s.present('/usr/lib/libaot.dylib'), 'an m27aot target')
        self.assertTrue(s.present('/System/Library/Frameworks/F.framework/Versions/Current/F'), 'symlinked directory, file only in the cache')
        self.assertTrue(s.present('/usr/lib/libabs.dylib'), 'absolute symlink to a cache image')
        self.assertIsNone(s.present('@rpath/libx86.dylib'))


class CacheDir(unittest.TestCase):
    def test_precedence(self):
        with tempfile.TemporaryDirectory() as t:
            def cache(name):
                d = os.path.join(t, name, 'System/Library/dyld')
                os.makedirs(d)
                open(os.path.join(d, 'dyld_shared_cache_x86_64'), 'wb').close()
                return os.path.join(t, name)
            env = {k: os.environ.pop(k, None) for k in ('M27_CACHE', 'M27_DATA', 'WORK', 'CACHE_SRC')}
            try:
                os.makedirs(os.path.join(t, 'work'))
                payload = os.path.join(t, 'work', 'payload')
                os.makedirs(payload)
                os.environ['WORK'] = os.path.join(t, 'work')
                os.environ['CACHE_SRC'] = cache('src')
                self.assertEqual(ic.cache_dir(), os.path.join(t, 'src'))
                os.rename(cache('pc'), os.path.join(payload, 'cache'))
                self.assertEqual(ic.cache_dir(), os.path.join(t, 'src'), 'an unfinished payload cache (no .done) is not used')
                open(os.path.join(payload, 'cache', '.done'), 'wb').close()
                self.assertEqual(ic.cache_dir(), os.path.join(payload, 'cache'))
                os.environ['M27_CACHE'] = cache('explicit')
                self.assertEqual(ic.cache_dir(), os.path.join(t, 'explicit'))
            finally:
                for k in env:
                    os.environ.pop(k, None)
                os.environ.update({k: v for k, v in env.items() if v is not None})


if __name__ == '__main__':
    unittest.main()
