#!/usr/bin/env python3
"""Stream a macOS 27 x86_64 root as a tar to stdout.

Layers (later wins on the same path):
  1. /System/Library/Templates/Data     -> /   (the Data volume template: private/, Library/, Users/ ...)
  2. the running 27 system: System, usr, bin, sbin, root symlinks
  3. the Rosetta cryptex (x86_64 dyld shared cache + on-disk x86_64 dylibs) -> /
Every Mach-O is reduced to its x86_64 slice. An arm-only Mach-O is replaced by the Tahoe x86_64 build of the
same path (tahoe_x86/), with imports missing from 27 marked weak; with no Tahoe build it is dropped. Paths in
r273/pipeline/aot_targets.txt get no stand-in: their m27aot build is installed later (guest/apply.sh).
A thin slice whose imports or dylibs the shipped x86 dyld cache lacks (the host can be a newer build than the cache) gets
them made weak and is re-signed ad hoc (importcheck.py; M27_IMPORTCHECK=0 skips it).
Ownership and modes come from the source files. Decisions go to build.log.
Off the Mac the system is read from SRC_ROOT instead of / (see srcroot.py).
"""
import os, stat, sys, tarfile, io, subprocess, time
import importcheck
import machox
import srcroot

W = os.path.dirname(os.path.abspath(__file__))
D = os.environ.get('M27_DATA', W)  # data dir: tahoe_x86*, exports_all.txt, dsmos, build.log (pipeline sets it)
TAHOE = os.path.join(D, 'tahoe_x86')
ROSETTA = srcroot.path('System/Volumes/Preboot/Cryptexes/Rosetta')
APP = srcroot.path('System/Volumes/Preboot/Cryptexes/App')  # Safari
TEMPLATE = srcroot.path('System/Library/Templates/Data')
EXPORTS = os.path.join(D, 'exports_all.txt')
AOT_TARGETS = os.path.join(W, 'r273', 'pipeline', 'aot_targets.txt')


def aot_targets():
    """Paths m27aot builds (r273/pipeline/aot_targets.txt): they get no Tahoe stand-in, guest/apply.sh installs the
    recompiled 27.3 binary there."""
    try:
        with open(AOT_TARGETS) as f:
            return {l.strip() for l in f if l.strip() and not l.lstrip().startswith('#')}
    except FileNotFoundError:
        return set()

SKIP_PREFIX = (
    'System/Volumes/', 'System/Library/AssetsV2/', 'System/Library/Templates/', 'System/Library/Kernels/',
    'System/Library/Assistant/', 'System/Library/Caches/com.apple.kernelcaches/',
    'System/Library/Desktop Pictures/.thumbnails/', 'System/Library/dyld/',
    'usr/standalone/firmware/', 'System/Library/KernelCollections/',
)
# The sealed macOS system volume holds only these under /usr. Everything else on a host (/usr/local, Homebrew links,
# /usr/X11 symlinks into /opt) belongs to the machine the root is built on and must never be shipped.
USR_ALLOW = ('bin', 'lib', 'libexec', 'sbin', 'share', 'standalone')
# Binaries m27aot cannot translate yet (it lifts their instructions as traps) and that nothing needs at boot. They are left
# out of the root rather than shipped as their Tahoe x86_64 build.
NO_TRANSLATION_DROP = ('usr/bin/afscexpand',)  # afsc decompression CLI; 2 ldst forms unsupported
ROSETTA_SKIP = ('System/Library/dyld/aot_shared_cache',)

log = open(os.path.join(D, 'build.log'), 'w')
stats = {'thin': 0, 'fixed': 0, 'aot': 0, 'standin': 0, 'dropped': 0, 'plain': 0, 'unreadable': 0, 'weakened': 0, 'bytes': 0}
exports = None
emitted = {}  # path -> layer, for override order


def load_exports():
    global exports
    if exports is None:
        with open(EXPORTS) as f:
            exports = set(l.rstrip('\n') for l in f)
    return exports


def ti_from(st, name):
    ti = tarfile.TarInfo(name)
    ti.mode = stat.S_IMODE(st.st_mode)
    ti.uid, ti.gid = st.st_uid, st.st_gid
    ti.uname = ti.gname = ''
    ti.mtime = int(st.st_mtime)
    return ti


def standin(rel):
    p = os.path.join(TAHOE, rel)
    if not os.path.isfile(p):
        return None
    with open(p, 'rb') as f:
        d = f.read()
    t = machox.x86_slice(d)
    if t is None:
        return None
    ex = load_exports()
    missing = {n for n, weak in machox.imports(t).items() if not weak and n not in ex}
    if missing:
        t, c = machox.weaken(t, missing)
        stats['weakened'] += c
        log.write(f'weak {c} {rel}\n')
    return t


def collect(root, prefix_map, skip, layer, out):
    """Walk `root`, record entries into out[rel] = (layer, abs, st)."""
    root = root.rstrip('/')
    for dirpath, dirnames, filenames in os.walk(root, followlinks=False):
        relbase = os.path.relpath(dirpath, root)
        relbase = '' if relbase == '.' else relbase
        keep = []
        for d in dirnames:
            rel = prefix_map(os.path.join(relbase, d))
            if rel is None or any((rel + '/').startswith(s) for s in skip):
                continue
            a = os.path.join(dirpath, d)
            try:
                st = srcroot.lstat(a)
            except OSError:
                continue
            out[rel] = (layer, a, st)
            if stat.S_ISDIR(st.st_mode):
                keep.append(d)
        dirnames[:] = keep
        for fn in filenames:
            rel = prefix_map(os.path.join(relbase, fn))
            if rel is None or any(rel.startswith(s) for s in skip):
                continue
            a = os.path.join(dirpath, fn)
            try:
                out[rel] = (layer, a, srcroot.lstat(a))
            except OSError:
                pass


def main():
    out = {}
    # layer 1: data template
    collect(TEMPLATE, lambda r: r, (), 1, out)
    # layer 2: the system volume
    for top in ('System', 'usr', 'bin', 'sbin'):
        skip = SKIP_PREFIX
        if top == 'usr':
            # explicit allowlist: skip every top-level entry of /usr that is not in USR_ALLOW
            skip = SKIP_PREFIX + tuple('usr/' + e + '/' for e in os.listdir(srcroot.path('usr')) if e not in USR_ALLOW)
        collect(srcroot.path(top), lambda r, t=top: os.path.join(t, r), skip, 2, out)
    for top in ('System', 'usr', 'bin', 'sbin'):
        out[top] = (2, srcroot.path(top), srcroot.lstat(srcroot.path(top)))
    for name in ('etc', 'tmp', 'var', '.file'):
        out[name] = (2, srcroot.path(name), srcroot.lstat(srcroot.path(name)))
    # layer 3: rosetta cryptex (x86_64 cache and dylibs)
    collect(ROSETTA, lambda r: r, ROSETTA_SKIP, 3, out)
    # the App cryptex, whole, where /Applications/Safari.app points (nothing mounts cryptexes here)
    if not os.path.isfile(os.path.join(APP, 'System/Applications/Safari.app/Contents/MacOS/Safari')):
        sys.exit(f'no Safari in the App cryptex {APP} (step 05 extracts it)')
    collect(APP, lambda r: os.path.join('System/Cryptexes/App', r), (), 3, out)

    aot = aot_targets()
    chk = importcheck.for_pipeline(aot)
    tf = tarfile.open(fileobj=sys.stdout.buffer, mode='w|', format=tarfile.PAX_FORMAT)
    # mount points the system volume has as empty dirs
    for d in ('System/Volumes', 'System/Volumes/Data', 'System/Volumes/Preboot', 'System/Volumes/VM',
              'System/Volumes/Update', 'System/Volumes/xarts', 'System/Volumes/iSCPreboot',
              'System/Volumes/Hardware', 'Volumes', 'dev', 'System/Cryptexes', 'System/Cryptexes/OS',
              'System/Cryptexes/App', 'System/Cryptexes/Rosetta', 'System/Library/dyld'):
        if d in out and stat.S_ISDIR(out[d][2].st_mode):
            continue
        ti = tarfile.TarInfo(d)
        ti.type, ti.mode, ti.uid, ti.gid, ti.mtime = tarfile.DIRTYPE, 0o755, 0, 0, int(time.time())
        out.pop(d, None)
        tf.addfile(ti)
    t0 = time.time()
    n = 0
    for rel in sorted(out):
        layer, a, st = out[rel]
        if rel == 'System/Volumes' or rel.startswith('System/Volumes/'):
            continue
        ti = ti_from(st, rel)
        m = st.st_mode
        if stat.S_ISDIR(m):
            ti.type = tarfile.DIRTYPE
            tf.addfile(ti)
            continue
        if stat.S_ISLNK(m):
            ti.type = tarfile.SYMTYPE
            ti.linkname = os.readlink(a)
            tf.addfile(ti)
            continue
        if not stat.S_ISREG(m):
            continue
        # dyld caches of the rosetta cryptex go to /System/Library/dyld unchanged
        try:
            with open(a, 'rb') as f:
                head = f.read(8)
                k = machox.kind(head)
                if k is None:
                    f.seek(0)
                    ti.size = st.st_size
                    tf.addfile(ti, f)
                    stats['plain'] += 1
                    stats['bytes'] += st.st_size
                    n += 1
                    continue
                f.seek(0)
                data = f.read()
        except PermissionError:
            stats['unreadable'] += 1
            log.write(f'unreadable {rel}\n')
            continue
        t = machox.x86_slice(data)
        if t is not None:
            stats['thin'] += 1
            if chk:
                t2, notes = chk.fix(rel, t)
                for note in notes:
                    log.write(note + '\n')
                if t2 is not t:
                    stats['fixed'] += 1
                    t = t2
        elif machox.has_arm(data) and rel in aot:
            stats['aot'] += 1
            log.write(f'aot {rel}\n')
            continue
        elif machox.has_arm(data):
            t = None if rel in NO_TRANSLATION_DROP else standin(rel)
            if t is None:
                stats['dropped'] += 1
                log.write(f'dropped {rel}\n')
                continue
            stats['standin'] += 1
            log.write(f'standin {rel}\n')
        else:
            t = data  # other Mach-O (e.g. i386-only leftovers); keep as is
            stats['plain'] += 1
        ti.size = len(t)
        tf.addfile(ti, io.BytesIO(t))
        stats['bytes'] += len(t)
        n += 1
        if n % 20000 == 0:
            sys.stderr.write(f'{n} files {stats["bytes"] / 1e9:.1f} GB {time.time() - t0:.0f}s\n')
    tf.close()
    log.write(repr(stats) + '\n')
    log.close()
    sys.stderr.write(repr(stats) + '\n')


if __name__ == '__main__':
    main()
