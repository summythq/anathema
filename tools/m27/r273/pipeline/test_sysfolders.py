#!/usr/bin/env python3
"""Run the bytes of sysfolders.bin as they go into the cache, over a small volume made up here. x86_64 only.

The last test breaks each rule of sysfolders.c once and expects the cases to notice (needs clang)."""
import ctypes, mmap, os, platform, shutil, struct, unittest

import sysfolders

ROOTFS, OTHER_FLAGS = 0x4000, 0x0480d000 & ~0x4000
# /usr/share/firmlinks of a genuine 27.3 (26C62): what a Mac keeps on the Data volume
FIRMLINKS = '''/AppleInternal /Applications /Library /System/Library/Caches /System/Library/Assets /System/Library/PreinstalledAssets
/System/Library/AssetsV2 /System/Library/PreinstalledAssetsV2 /System/Library/CoreServices/CoreTypes.bundle/Contents/Library
/System/Library/Speech /Users /Volumes /cores /opt /pkg /private /usr/local /usr/libexec/cups /usr/share/snmp'''.split()

SYSTEM = ['/System/Applications/Calculator.app', '/System/Library/CoreServices/Finder.app/Contents/Info.plist',
          '/System/Library/CoreServices/CoreTypes.bundle/Contents/Info.plist', '/System/Library/SpeechBase/a',
          '/System/Library/Frameworks/Speech.framework', '/System/Library/AssetsV3', '/System/Library/Cachesx', '/System/VolumesX/a',
          '/usr/bin/true', '/usr/libexec/cupsd', '/usr/localx', '/usr/share/snmpx', '/usr/lib/dyld', '/bin/sh', '/sbin/launchd']
USER = ['/', '/SystemX/a.app', '/System2', '/usrx/a', '/binx', '/sbinx', '/Applications/A.app', '/Users/a/System/A.app', '/Library/A.app',
        '/private/var/tmp/usr/bin/a', '/System/Volumes', '/System/Volumes/Data/Applications/A.app', '/System/Volumes/Preboot/a',
        '/.vol/1', '/dev/null', '/etcetera'] + FIRMLINKS + [f + '/A.app' for f in FIRMLINKS]
LINKS = {'/Users/a/calc': '/System/Applications/Calculator.app', '/System/Library/out': '/Users/a/Evil.app',
         '/System/Volumes/Data/System': '/System', '/System/Library/rel': '../../Applications/A.app', '/var': 'private/var',
         '/System/Library/parent': '/Users/a'}
MORE = ['/Users/a/Evil.app/x', '/private/var/tmp/x']
# (what the caller says, whether it is macOS's own)
SPELLINGS = [('/Users/a/calc', True), ('/users/A/CALC', True), ('/system/applications/calculator.APP', True), ('/System/Library/out', False),
             ('/System/Library/out/x', False), ('/System/Library/parent/Evil.app', False), ('/System/Library/rel', False),
             ('/System/../Applications/A.app', False), ('/System/Library/../../Users/a/Evil.app', False), ('/usr/bin/../local/A.app', False),
             ('//System//Library/./Speech/A.app', False), ('/system/library/SPEECH/A.app', False), ('/Applications/../System/Applications/Calculator.app/', True),
             ('/System/Volumes/Data/System/Applications/Calculator.app', True), ('/var/tmp/x', False), ('/USR/LOCAL/A.app', False)]


FAILS = '/usr/bin/fails'


class Volume:
    def __init__(self):
        self.real = {'/': '/'}  # small letters -> the name on the disk
        for p in SYSTEM + USER + MORE + list(LINKS):
            parts = p.strip('/').split('/')
            for i in range(1, len(parts) + 1):
                q = '/' + '/'.join(parts[:i])
                self.real.setdefault(q.lower(), q)

    def find(self, path, depth=0):
        at, parts = '/', path.split('/')
        for i, part in enumerate(parts):
            if part in ('', '.'):
                continue
            if part == '..':
                at = os.path.dirname(at)
                continue
            at = self.real.get(os.path.join(at, part).lower())
            if at is None or depth > 8:
                return None
            if at in LINKS:
                return self.find('/'.join([os.path.join(os.path.dirname(at), LINKS[at])] + parts[i + 1:]), depth + 1)
        return at


def run(code, calls, path, flags, attr, statfs_rc=0):
    """(return value, f_flags after it). attr(path) = getattrlist's answer as bytes, or None for an error.

    For FAILS it is an error that leaves a good answer behind."""
    asked = []

    @ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_char_p, ctypes.c_void_p)
    def statfs(p, buf):
        if not statfs_rc:
            ctypes.memmove(buf + 64, struct.pack('<I', flags), 4)
        return statfs_rc

    @ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_char_p, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_uint32)
    def getattrlist(p, want, buf, size, options):
        asked.append((ctypes.string_at(want, 24), options))
        a = attr(p.decode())
        ctypes.memset(buf, 0xaa, size)  # an error leaves rubbish
        ctypes.memmove(buf, a or b'', min(len(a or b''), size))
        return -1 if a is None or path == FAILS else 0

    m = mmap.mmap(-1, 0x1000, prot=mmap.PROT_READ | mmap.PROT_WRITE | mmap.PROT_EXEC)
    base = ctypes.addressof(ctypes.c_char.from_buffer(m))
    targets, jumps = {}, b''
    for name, fn in (('_real_statfs', statfs), ('_getattrlist', getattrlist)):
        targets[name] = base + 0x800 + len(jumps)
        jumps += b'\x48\xb8' + struct.pack('<Q', ctypes.cast(fn, ctypes.c_void_p).value) + b'\xff\xe0'
    m[:len(code)] = sysfolders.link(code, base, targets, calls)
    m[0x800:0x800 + len(jumps)] = jumps
    buf = ctypes.create_string_buffer(b'\x55' * 2168, 2168)
    r = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_char_p, ctypes.c_void_p)(base)(path.encode(), buf)
    assert all(a == (struct.pack('<HHIIIII', 5, 0, 0x08000000, 0, 0, 0, 0), 0) for a in asked), asked
    return r, struct.unpack_from('<I', buf, 64)[0]


def answer(real, **change):
    b = real.encode() + b'\0'
    f = dict(length=12 + (len(b) + 3 & ~3), offset=8, size=len(b)) | change
    return struct.pack('<IiI', f['length'], f['offset'], f['size']) + b.ljust(len(b) + 3 & ~3, b'\0')


def wrong(code, calls):
    """every case the code gets wrong"""
    vol, bad = Volume(), []

    def check(what, path, own, attr, flags=ROOTFS | OTHER_FLAGS, rc=0, after=None):
        got = run(code, calls, path, flags, attr, rc)
        want = (rc, after if after is not None else flags if own else flags & ~ROOTFS)
        if got != want:
            bad.append((what, got, want))

    def attr(p):
        r = vol.find(p)
        return r and answer(r)

    for p in SYSTEM:
        check(p, p, True, attr)
    for p in USER:
        check(p, p, False, attr)
    for p, own in SPELLINGS:
        assert vol.find(p), p
        check(p, p, own, attr)
    ok = '/usr/bin/true'
    check('another volume stays as it is', '/x', True, lambda p: None, flags=OTHER_FLAGS)
    check('statfs fails', ok, True, lambda p: answer(p), rc=-1, after=0x55555555)
    check('another volume, a path like ours', ok, True, lambda p: answer(p), flags=OTHER_FLAGS)
    check('no path', ok, False, lambda p: None)
    check('an error after an answer', FAILS, False, lambda p: answer(p))
    check('a name as somebody typed it', ok, False, lambda p: answer('/System/library/SPEECH/A.app'))
    check('path cut off', ok, False, lambda p: answer(p, length=0x2000))
    check('path longer than the buffer', ok, False, lambda p: answer(p, size=0x1000))
    check('longer than the answer', ok, False, lambda p: answer(p, size=40) + bytes(40))
    check('empty', ok, False, lambda p: answer(p, size=0))
    check('path elsewhere', ok, False, lambda p: answer(p, offset=12))
    check('no NUL', ok, False, lambda p: answer(p, size=8))
    long = '/usr/' + 'x' * 1018
    check('the longest path', long, True, lambda p: answer(p))
    check('one more', long, False, lambda p: answer(p + 'x'))
    return bad


# (what is broken, text in sysfolders.c, instead)
BROKEN = [
    ('the flag is not taken away', 'fs->f_flags &= ~MNT_ROOTFS;', ''),
    ('other flags go too', 'fs->f_flags &= ~MNT_ROOTFS;', 'fs->f_flags = 0;'),
    ('never put back', 'fs->f_flags |= MNT_ROOTFS;', ''),
    ('put on files of other volumes', '!(fs->f_flags & MNT_ROOTFS)', '0'),
    ('an error of getattrlist ignored', 'if (getattrlist(path, &want, &real, sizeof real, 0))', 'if (getattrlist(path, &want, &real, sizeof real, 0) & 0)'),
    ('refused folders ignored', ' && !below(real.path, other_volumes, 0x20)', ''),
    ('refused folders by exact case', 'other_volumes, 0x20', 'other_volumes, 0'),
    ('no end of a name needed', "(!*p || *p == '/')", '1'),
    ('only what lies in a folder', "(!*p || *p == '/')", "*p == '/'"),
    ('the length', 'real.length > sizeof real || ', ''),
    ('the offset', 'real.offset != 8 || ', ''),
    ('an empty path', 'real.size < 2 || ', ''),
    ('size against the answer', 'real.size > real.length - 12 ||', ''),
    ('the NUL', 'real.path[real.size - 1])', '0)'),
    ('statfs failed', 'if (r || ', 'if ('),
] + [(f'without {f}', f'\t"{f}\\0"', '\t""') for f in FIRMLINKS + ['/System/Volumes'] if f.startswith(('/System/', '/usr/'))] \
  + [(f'without {f}', f'{f}\\0', '') for f in ('/bin', '/sbin')] + [('without /usr', '/System\\0/usr\\0', '/System\\0'), ('without /System', '"/System\\0/usr', '"/usr')]


class InTheCache(unittest.TestCase):
    """What payload.rs and gen_cache.py write is sysfolders.bin, linked for 26C62's addresses."""
    # behind Security, its stubs of statfs and getattrlist, statfs' slot
    CODE, STATFS, GETATTRLIST, SLOT = 0x7ff808777a40, 0x7ff808777514, 0x7ff808776fc8, 0x7ff840062958

    def test_bytes(self):
        blob = sysfolders.blob()
        moved = self.CODE + len(blob)
        want = sysfolders.link(blob, self.CODE, {'_real_statfs': moved, '_getattrlist': self.GETATTRLIST})
        want += b'\xff\x25' + struct.pack('<i', self.SLOT - moved - 6)
        with open(os.path.join(sysfolders.HERE, 'sysfolders.26C62.bin'), 'rb') as f:
            self.assertEqual(f.read(), want)

    def test_list_is_the_firmlinks(self):
        text = sysfolders.blob().split(b'/System/Volumes\0')[1]
        have = [t.decode() for t in text.split(b'\0') if t]
        self.assertEqual(have, [f for f in FIRMLINKS if f.startswith(('/System/', '/usr/'))])


@unittest.skipUnless(platform.machine() in ('x86_64', 'AMD64'), 'runs x86_64 code')
class Rule(unittest.TestCase):
    def test_cases(self):
        self.assertEqual(wrong(sysfolders.blob(), sysfolders.CALLS), [])

    @unittest.skipUnless(shutil.which('clang'), 'no clang')
    def test_source(self):
        # not its bytes or where its calls are: every version of clang places them differently
        self.assertEqual(wrong(*sysfolders.build(sysfolders.source())), [])

    @unittest.skipUnless(shutil.which('clang'), 'no clang')
    def test_each_rule_broken_is_noticed(self):
        text = sysfolders.source()
        for what, old, new in BROKEN:
            with self.subTest(what):
                self.assertEqual(text.count(old), 1, old)
                code = sysfolders.build(text.replace(old, new))
                pid = os.fork()  # broken code may crash
                if not pid:
                    os._exit(1 if wrong(*code) else 0)
                rc = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])
                # a crash counts: SIGILL, SIGSEGV, or SIGBUS (the empty path reads 4 GB further on, whatever lies there)
                self.assertIn(rc, (1, -4, -7, -11), 'not noticed')


if __name__ == '__main__':
    unittest.main()
