"""Where the 27.3 system is read from.

On the Mac it is / itself and nothing here changes anything. Off the Mac, SRC_ROOT is a tree extracted from Apple's
installer by r273/pipeline/05-src-portable.sh. There every file belongs to the user who extracted it, setuid bits
are gone and root-only files were made readable, so the real modes, owners and mtimes come from the tree's
.m27_meta.tsv (path, kind, mode in octal, uid, gid, mtime, ...; paths relative to SRC_ROOT) instead of lstat."""
import os
import stat

ROOT = os.environ.get('SRC_ROOT') or '/'
_meta = None


def path(rel):
    return os.path.join(ROOT, rel)


def _load():
    global _meta
    if _meta is None:
        _meta = {}
        tsv = path('.m27_meta.tsv')
        if ROOT != '/' and os.path.isfile(tsv):
            with open(tsv, encoding='utf-8', errors='surrogateescape') as f:
                for line in f:
                    p = line.rstrip('\n').split('\t')
                    if len(p) >= 6 and not p[0].startswith('#'):
                        _meta[p[0]] = (int(p[2], 8), int(p[3]), int(p[4]), int(p[5]))
    return _meta


def lstat(p):
    """os.lstat, with the macOS mode bits, owner and mtime when p is in an extracted tree."""
    st = os.lstat(p)
    if ROOT == '/':
        return st
    m = _load().get(os.path.relpath(p, ROOT))
    v = list(st)
    if m is None:  # not in the installer's metadata: root:wheel, as on the system volume
        v[4] = v[5] = 0
    else:
        v[0] = stat.S_IFMT(st.st_mode) | m[0]
        v[4], v[5], v[8] = m[1], m[2], m[3]
    return os.stat_result(v)


def owner_of(rel):
    """lstat of the 27 file at rel (system volume, else the data template), or None."""
    for p in (rel, 'System/Library/Templates/Data/' + rel):
        try:
            return lstat(path(p))
        except OSError:
            pass
    return None


if __name__ == '__main__':  # self-check: python3 srcroot.py
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        os.makedirs(os.path.join(d, 'usr/bin'))
        open(os.path.join(d, 'usr/bin/sudo'), 'w').close()
        open(os.path.join(d, 'usr/bin/other'), 'w').close()
        with open(os.path.join(d, '.m27_meta.tsv'), 'w') as f:
            f.write('usr/bin/sudo\tf\t4511\t0\t0\t1700000000\t0\t\n')
        ROOT, _meta = d, None
        s = owner_of('usr/bin/sudo')
        assert stat.S_ISREG(s.st_mode) and stat.S_IMODE(s.st_mode) == 0o4511 and s.st_uid == 0, s
        assert int(s.st_mtime) == 1700000000, s
        o = owner_of('usr/bin/other')
        assert o.st_uid == 0 and o.st_gid == 0, o
        assert owner_of('usr/bin/missing') is None
    print('srcroot: ok')
