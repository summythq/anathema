#!/usr/bin/env python3
"""Overlay tar of the Tahoe stand-ins that had to be changed, re-signed ad hoc with Apple's identifier and
entitlements (the changed bytes no longer match Apple's page hashes and the kernel kills the process on page-in):
  - imports missing from 27 patched weak
  - "Dont Steal Mac OS X" protected segments (loginwindow, SystemUIServer, mds) decrypted, since this kernel
    has no DSMOS kext to register a text crypter and load_segment fails the exec with LOAD_FAILURE"""
import os, io, stat, struct, subprocess, sys, tarfile, tempfile
import machox
from build_root import aot_targets

W = os.path.dirname(os.path.abspath(__file__))
D = os.environ.get('M27_DATA', W)  # data dir: tahoe_x86*, exports_all.txt, dsmos, build.log (pipeline sets it)
SRCS = [os.path.join(D, 'tahoe_x86'), os.path.join(D, 'tahoe_x86b')]
TPL = 'System/Library/Templates/Data/'
exports = set(l.rstrip('\n') for l in open(os.path.join(D, 'exports_all.txt')))


def owner_of(rel):
    for p in ('/' + rel, '/System/Library/Templates/Data/' + rel):
        try:
            return os.lstat(p)
        except OSError:
            pass
    return None


def protected(thin):
    """True if a thin x86_64 Mach-O has an SG_PROTECTED_VERSION_1 segment"""
    ncmds, = struct.unpack_from('<I', thin, 16)
    off = 32
    for _ in range(ncmds):
        cmd, cs = struct.unpack_from('<II', thin, off)
        if cmd == 0x19 and struct.unpack_from('<I', thin, off + 68)[0] & 8:
            return True
        off += cs
    return False


def undsmos(thin, tmp):
    """decrypt the protected segments with ./dsmos (Blowfish-CBC with the SMC OS key, as the DSMOS kext does)"""
    a, b = os.path.join(tmp, 'prot'), os.path.join(tmp, 'clear')
    open(a, 'wb').write(thin)
    subprocess.run([os.path.join(D, 'dsmos'), a, b], check=True, capture_output=True)
    return open(b, 'rb').read()


def identity(thin, tmp):
    """(identifier, path of an entitlements plist or None) from a thin slice's original signature"""
    p = os.path.join(tmp, 'orig')
    open(p, 'wb').write(thin)
    d = subprocess.run(['codesign', '-d', '-v', p], capture_output=True, text=True).stderr
    ident = next((l.split('=', 1)[1] for l in d.splitlines() if l.startswith('Identifier=')), None)
    x = subprocess.run(['codesign', '-d', '--entitlements', '-', '--xml', p], capture_output=True).stdout
    ents = None
    if x.strip().startswith(b'<?xml') or x.strip().startswith(b'<plist'):
        ents = os.path.join(tmp, 'ents.plist')
        open(ents, 'wb').write(x)
    return ident, ents


def main():
    tf = tarfile.open(fileobj=sys.stdout.buffer, mode='w|', format=tarfile.PAX_FORMAT)
    n = bad = 0
    tmp = tempfile.mkdtemp()
    aot = aot_targets()  # m27aot builds these; no Tahoe stand-in
    for src in SRCS:
        for dirpath, _d, files in os.walk(src):
            for fn in files:
                a = os.path.join(dirpath, fn)
                st0 = os.lstat(a)
                if not stat.S_ISREG(st0.st_mode):
                    continue
                os.chmod(a, st0.st_mode | 0o400)
                data = open(a, 'rb').read()
                os.chmod(a, st0.st_mode)
                if not machox.kind(data[:8]):
                    continue
                t = machox.x86_slice(data)
                if t is None:
                    continue
                missing = {s for s, weak in machox.imports(t).items() if not weak and s not in exports}
                prot = protected(t)
                if not missing and not prot:
                    continue
                rel = os.path.relpath(a, src)
                dst = rel[len(TPL):] if rel.startswith(TPL) else rel
                if dst in aot:
                    continue
                # read the identifier and entitlements from Apple's signature before weakening: once the
                # bytes change the signature no longer validates and codesign cannot preserve them
                ident, ents = identity(t, tmp)
                if prot:
                    t = undsmos(t, tmp)
                if missing:
                    t, _c = machox.weaken(t, missing)
                p = os.path.join(tmp, 'bin')
                open(p, 'wb').write(t)
                cmd = ['codesign', '-f', '-s', '-', '-i', ident or os.path.basename(dst)]
                if ents:
                    cmd += ['--entitlements', ents]
                r = subprocess.run(cmd + [p], capture_output=True, text=True)
                if r.returncode != 0:
                    bad += 1
                    sys.stderr.write(f'sign failed {dst}: {r.stderr.strip()[:120]}\n')
                    continue
                signed = open(p, 'rb').read()
                st = owner_of(dst) or st0
                ti = tarfile.TarInfo(dst)
                ti.mode, ti.uid, ti.gid, ti.mtime = stat.S_IMODE(st.st_mode), st.st_uid, st.st_gid, int(st.st_mtime)
                if owner_of(dst) is None:
                    ti.uid = ti.gid = 0
                ti.size = len(signed)
                tf.addfile(ti, io.BytesIO(signed))
                n += 1
    tf.close()
    sys.stderr.write(f'signed {n}, failed {bad}\n')


if __name__ == '__main__':
    main()
