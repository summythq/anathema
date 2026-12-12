#!/usr/bin/env python3
"""Weaken what the target's x86_64 dyld shared cache cannot satisfy.

Every x86_64 Mach-O the root ships (the thin slices of 27.3's universal binaries, the Rosetta cryptex's own files and the
m27aot builds) is linked against the host it was made on, but it runs against the cache the root ships. When the host is
a newer build than that cache (this Mac is 26C60, the shipped cache is 26C5056a), a binary can import a symbol or a whole
dylib the cache lacks, and dyld then refuses to launch it. Each such import is made weak (a missing symbol binds to 0, a
missing LC_LOAD_DYLIB becomes LC_LOAD_WEAK_DYLIB), and the binary is re-signed ad hoc with its own identifier and
entitlements, since the changed bytes no longer match the signature.

The shipped cache is the source of truth: its images and their export tries (read straight from the cache files, no
extraction), with re-exports followed. A dylib that is not in the cache counts as present when the root ships a file at
that path. The symbols of such an on-disk dylib are not checked.

usage: importcheck.py aot DIR            weaken the m27aot builds listed in DIR/list.tsv in place (step 40)
       importcheck.py check FILE...      print what would be weakened in thin x86_64 files (or fat ones with an x86_64 slice)
The cache is $M27_CACHE, else $WORK/payload/cache, else $CACHE_SRC, else the host's Rosetta cryptex (see cache_dir).
"""
import glob, mmap, os, struct, subprocess, sys, tempfile

import machox
import srcroot

BASE_MAGIC = b'dyld_v1'
CHECKED_TYPES = (machox.MH_EXECUTE, machox.MH_DYLIB, machox.MH_BUNDLE)  # not kexts, dyld, objects


def uleb(b, p):
    v = sh = 0
    while True:
        c = b[p]
        p += 1
        v |= (c & 0x7F) << sh
        sh += 7
        if not c & 0x80:
            return v, p


def trie_lookup(t, base, end, name):
    """Look `name` (bytes) up in the export trie t[base:end] (any bytes-like with find(), e.g. an mmap), following one
    path instead of walking the whole trie. Returns None, or (flags, reexport ordinal, reexport name) with the last two
    only for a re-export."""
    p, rest = 0, name
    while True:
        size, q = uleb(t, base + p)
        if not rest:
            if not size:
                return None
            flags, q = uleb(t, q)
            if flags & 8:  # EXPORT_SYMBOL_FLAGS_REEXPORT: ordinal, then the name in that dylib ("" = same name)
                o, q = uleb(t, q)
                e = t.find(b'\0', q, end)
                return flags, o, bytes(t[q:e]).decode('utf-8', 'replace')
            return flags, 0, ''
        q += size
        n = t[q]
        q += 1
        for _ in range(n):
            e = t.find(b'\0', q, end)
            label = bytes(t[q:e])
            off, q = uleb(t, e + 1)
            if rest.startswith(label):
                p, rest = off, rest[len(label):]
                break
        else:
            return None


class DyldCache:
    """The x86_64 dyld shared cache files in `d` (a directory holding dyld_shared_cache_x86_64 and its .01 ...)."""

    def __init__(self, d):
        self.maps = []  # (vmaddr, size, fileoff, mmap)
        self.main = None
        self.images = {}  # install name -> vmaddr of its mach header
        self._info = {}
        self._memo = {}
        for f in sorted(glob.glob(os.path.join(d, 'dyld_shared_cache_x86_64*'))):
            if f.endswith(('.map', '.atlas', '.symbols')):
                continue
            with open(f, 'rb') as fh:
                mm = mmap.mmap(fh.fileno(), 0, access=mmap.ACCESS_READ)
            if mm[:7] != BASE_MAGIC:
                continue
            moff, mcnt = struct.unpack_from('<II', mm, 0x10)
            for i in range(mcnt):
                a, s, fo, _mx, _ip = struct.unpack_from('<QQQII', mm, moff + 32 * i)
                self.maps.append((a, s, fo, mm))
            if self.main is None:
                self.main = mm
        if self.main is None:
            raise FileNotFoundError(f'no dyld_shared_cache_x86_64 in {d}')
        io, ic = struct.unpack_from('<II', self.main, 0x18)
        if not ic:  # newer header layout
            io, ic = struct.unpack_from('<II', self.main, 0x1C0)
        for i in range(ic):
            addr, _mt, _ino, po, _ = struct.unpack_from('<QQQII', self.main, io + 32 * i)
            self.images[self.main[po:self.main.find(b'\0', po)].decode('utf-8', 'replace')] = addr

    def _at(self, va):
        for a, s, fo, mm in self.maps:
            if a <= va < a + s:
                return mm, fo + va - a
        raise KeyError(hex(va))

    def _image(self, path):
        """(mmap, trie start, trie end, [(cmd, dylib name)]) of an image, None when it has no export trie"""
        if path not in self._info:
            mm, off = self._at(self.images[path])
            ncmds, sizeofcmds = struct.unpack_from('<II', mm, off + 16)
            lc, p, linkedit, trie, deps = bytes(mm[off + 32:off + 32 + sizeofcmds]), 0, None, None, []
            for _ in range(ncmds):
                cmd, size = struct.unpack_from('<II', lc, p)
                if cmd == 0x19 and lc[p + 8:p + 24].split(b'\0')[0] == b'__LINKEDIT':
                    linkedit = struct.unpack_from('<QQQQ', lc, p + 24)  # vmaddr, vmsize, fileoff, filesize
                elif cmd == 0x80000033:  # LC_DYLD_EXPORTS_TRIE
                    trie = struct.unpack_from('<II', lc, p + 8)
                elif cmd in (0x22, 0x80000022):  # LC_DYLD_INFO(_ONLY): the older place of the trie
                    f = struct.unpack_from('<10I', lc, p + 8)
                    trie = trie or (f[8], f[9])
                elif cmd in machox.DYLIB_CMDS:
                    no = struct.unpack_from('<I', lc, p + 8)[0]
                    deps.append((cmd, lc[p + no:p + size].split(b'\0')[0].decode('utf-8', 'replace')))
                p += size
            info = None
            if linkedit and trie and trie[1]:
                tmm, to = self._at(linkedit[0] + (trie[0] - linkedit[2]))
                info = (tmm, to, to + trie[1], deps)
            self._info[path] = info
        return self._info[path]

    def has_image(self, path):
        return path in self.images

    def exports(self, path, sym, depth=0):
        """True/False: does the cache image `path` export `sym` (its own trie, then its re-exports). None when `path`
        is not in the cache or a re-export leads out of it (cannot tell)."""
        key = (path, sym)
        if key not in self._memo:
            self._memo[key] = self._exports(path, sym, depth)
        return self._memo[key]

    def _exports(self, path, sym, depth):
        if path not in self.images:
            return None
        info = self._image(path)
        if info is None or depth > 8:
            return None
        mm, start, end, deps = info
        hit = trie_lookup(mm, start, end, sym.encode())
        if hit is not None:
            flags, ordinal, name = hit
            if not flags & 8:
                return True
            if not 0 < ordinal <= len(deps):
                return None
            return self.exports(deps[ordinal - 1][1], name or sym, depth + 1)
        answer = False
        for cmd, dep in deps:
            if cmd == machox.LC_REEXPORT_DYLIB:
                r = self.exports(dep, sym, depth + 1)
                if r:
                    return True
                if r is None:
                    answer = None  # a re-exported library we cannot see might have it
        return answer


class CacheSet:
    """The target's dyld caches: the system one and the DriverKit one (a dext links its own set of libraries)."""

    def __init__(self, dirs):
        self.caches = [DyldCache(d) for d in dirs]

    def has_image(self, path):
        return any(c.has_image(path) for c in self.caches)

    def exports(self, path, sym):
        for c in self.caches:
            if c.has_image(path):
                return c.exports(path, sym)
        return None


class Shipped:
    """Does the root ship a file at a dylib's install name? `layers` are the source roots in override order (the
    Rosetta cryptex, then the system); `aot` the paths m27aot builds. Symlinks are followed inside each layer."""

    def __init__(self, layers, aot, cache):
        self.layers, self.aot, self.cache = layers, aot, cache
        self._memo = {}

    @staticmethod
    def _real(root, rel):
        """rel with symlinks resolved inside `root` (absolute targets stay in it); the tail past the first missing
        component is kept as is"""
        todo, done, hops = [c for c in rel.split('/') if c], [], 0
        while todo:
            c = todo.pop(0)
            if c == '.':
                continue
            if c == '..':
                if done:
                    done.pop()
                continue
            p = os.path.join(root, *done, c)
            if os.path.islink(p) and hops < 40:
                hops += 1
                t = os.readlink(p)
                if t.startswith('/'):
                    done = []
                todo = [x for x in t.split('/') if x] + todo
            else:
                done.append(c)
        return '/'.join(done)

    def present(self, path):
        """True/False, or None for @rpath-style names that cannot be judged"""
        if path.startswith('@'):
            return None
        if path not in self._memo:
            self._memo[path] = self._present(path)
        return self._memo[path]

    def _present(self, path):
        rel = path.lstrip('/')
        if self.cache.has_image('/' + rel) or rel in self.aot:
            return True
        for root in self.layers:
            real = self._real(root, rel)
            if self.cache.has_image('/' + real) or real in self.aot:
                return True
            f = os.path.join(root, real)
            if os.path.isfile(f):
                try:
                    with open(f, 'rb') as fh:
                        head = fh.read(4096)
                except OSError:
                    continue
                if any(s[0] == machox.CPU_X86_64 for s in machox.slices(head)):
                    return True
        return False


def identity(thin, tmp):
    """(identifier, path of an entitlements plist or None) from a thin slice's signature (codesign, or the portable
    shim, which supports exactly these forms)"""
    p = os.path.join(tmp, 'orig')
    with open(p, 'wb') as f:
        f.write(thin)
    d = subprocess.run(['codesign', '-d', '-v', p], capture_output=True, text=True).stderr
    ident = next((l.split('=', 1)[1] for l in d.splitlines() if l.startswith('Identifier=')), None)
    x = subprocess.run(['codesign', '-d', '--entitlements', '-', '--xml', p], capture_output=True).stdout
    ents = None
    if x.strip().startswith((b'<?xml', b'<plist')):
        ents = os.path.join(tmp, 'ents.plist')
        with open(ents, 'wb') as f:
            f.write(x)
    return ident, ents


def resign(original, changed, fallback_ident):
    """`changed` (bytes) signed ad hoc with the identifier and entitlements of `original`'s signature. The identity must
    be read from the original: once the bytes change its signature no longer validates."""
    with tempfile.TemporaryDirectory() as tmp:
        ident, ents = identity(original, tmp)
        p = os.path.join(tmp, 'bin')
        with open(p, 'wb') as f:
            f.write(changed)
        cmd = ['codesign', '-f', '-s', '-', '-i', ident or fallback_ident]
        if ents:
            cmd += ['--entitlements', ents]
        r = subprocess.run(cmd + [p], capture_output=True, text=True)
        if r.returncode != 0:
            raise RuntimeError(f'codesign failed: {r.stderr.strip()[:200]}')
        with open(p, 'rb') as f:
            return f.read()


class Checker:
    def __init__(self, cache, shipped, signer=resign):
        self.cache, self.shipped, self.signer = cache, shipped, signer

    def plan(self, thin):
        """(dylibs to make weak, [(symbol, library)] to make weak, dylibs missing that cannot be weak), all empty when
        the slice is fine. Weak dylibs and imports are left alone, and so are @rpath names."""
        if machox.filetype(thin) not in CHECKED_TYPES:
            return [], [], []
        deps = machox.dylibs(thin)
        gone = {i + 1 for i, (_c, name) in enumerate(deps) if self.shipped.present(name) is False}
        libs = [deps[o - 1][1] for o in sorted(gone) if deps[o - 1][0] == machox.LC_LOAD_DYLIB]
        stuck = [deps[o - 1][1] for o in sorted(gone) if deps[o - 1][0] in (machox.LC_REEXPORT_DYLIB, machox.LC_LOAD_UPWARD_DYLIB)]
        syms = []
        for name, ordinal, weak in machox.bind_imports(thin):
            if weak or not 0 < ordinal <= len(deps):
                continue
            cmd, lib = deps[ordinal - 1]
            if ordinal in gone:
                if cmd not in (machox.LC_REEXPORT_DYLIB, machox.LC_LOAD_UPWARD_DYLIB):
                    syms.append((name, lib))
            elif self.cache.exports(lib, name) is False:
                syms.append((name, lib))
        return libs, syms, stuck

    def fix(self, rel, thin):
        """(bytes, notes): `thin` with the dylibs and imports the cache lacks made weak and re-signed, plus one line per
        change for the build log. `thin` itself (the same object) when nothing needed changing."""
        try:
            libs, syms, stuck = self.plan(thin)
        except (KeyError, IndexError, ValueError, struct.error) as e:
            return thin, [f'checkfailed {rel} {e!r}']
        notes = [f'unfixable {rel} {n}' for n in stuck]
        if not libs and not syms:
            return thin, notes
        out, _ = machox.weaken_dylibs(thin, set(libs))
        out, _ = machox.weaken(out, {s for s, _l in syms})
        out = self.signer(thin, out, os.path.basename(rel))
        return out, notes + [f'weakdylib {rel} {n}' for n in libs] + [f'weakimport {rel} {l} {s}' for s, l in sorted(set(syms))]


def cache_dir():
    """The root of the cache the root ships (it holds System/Library/dyld): $M27_CACHE, else the payload's (step 50, patched and re-signed, same exports), else
    $CACHE_SRC, else this host's Rosetta cryptex (what step 50 starts from when CACHE_SRC is unset)."""
    work = os.environ.get('M27_DATA') or os.environ.get('WORK') or ''
    payload = os.path.join(work, 'payload', 'cache') if work else ''
    cands = [os.environ.get('M27_CACHE'), payload if os.path.isfile(os.path.join(payload, '.done')) else None,
             os.environ.get('CACHE_SRC'), srcroot.path('System/Volumes/Preboot/Cryptexes/Rosetta')]
    for c in cands:
        if c and os.path.isfile(os.path.join(c, 'System/Library/dyld/dyld_shared_cache_x86_64')):
            return c
    raise FileNotFoundError('no x86_64 dyld shared cache to check imports against (set M27_CACHE or CACHE_SRC, '
                            'or M27_IMPORTCHECK=0 to skip the check)')


def for_pipeline(aot):
    """The Checker the pipeline steps use, or None when M27_IMPORTCHECK=0"""
    if os.environ.get('M27_IMPORTCHECK') == '0':
        return None
    d = cache_dir()
    sys.stderr.write(f'importcheck: checking against the caches in {d}\n')
    dirs = [os.path.join(d, 'System/Library/dyld'), os.path.join(d, 'System/DriverKit/System/Library/dyld')]
    cache = CacheSet([x for x in dirs if os.path.isfile(os.path.join(x, 'dyld_shared_cache_x86_64'))])
    rosetta = srcroot.path('System/Volumes/Preboot/Cryptexes/Rosetta')
    return Checker(cache, Shipped([rosetta, srcroot.ROOT], aot, cache))


def _aot_targets():
    p = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'r273', 'pipeline', 'aot_targets.txt')
    with open(p) as f:
        return {l.strip() for l in f if l.strip() and not l.lstrip().startswith('#')}


def main(argv):
    if len(argv) < 2 or argv[0] not in ('aot', 'check'):
        sys.exit(__doc__)
    chk = for_pipeline(_aot_targets())
    if chk is None:
        return
    if argv[0] == 'check':
        for f in argv[1:]:
            with open(f, 'rb') as fh:
                t = machox.x86_slice(fh.read())
            libs, syms, stuck = chk.plan(t) if t else ([], [], [])
            print(f'{f}: {len(libs)} dylibs, {len(syms)} imports')
            for n in libs:
                print(f'  dylib {n}')
            for n in stuck:
                print(f'  missing and cannot be weak: {n}')
            for s, l in sorted(set(syms)):
                print(f'  import {s} from {l}')
        return
    d = argv[1]
    changed = imports = dylibs = 0
    with open(os.path.join(d, 'list.tsv')) as f:
        rows = [l.rstrip('\n').split('\t') for l in f if l.strip()]
    for rel, fn in rows:
        p = os.path.join(d, fn)
        with open(p, 'rb') as fh:
            t = fh.read()
        if machox.kind(t[:8]) != 'thin':
            continue
        out, notes = chk.fix(rel, t)
        for n in notes:
            print(n)
        if out is t:
            continue
        changed += 1
        dylibs += sum(n.startswith('weakdylib') for n in notes)
        imports += sum(n.startswith('weakimport') for n in notes)
        mode = os.stat(p).st_mode
        with open(p + '.tmp', 'wb') as fh:
            fh.write(out)
        os.chmod(p + '.tmp', mode)
        os.replace(p + '.tmp', p)
    sys.stderr.write(f'importcheck: {changed} of {len(rows)} builds changed: {dylibs} dylibs, {imports} imports made weak\n')


if __name__ == '__main__':
    main(sys.argv[1:])
