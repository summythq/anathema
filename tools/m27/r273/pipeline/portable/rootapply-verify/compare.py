#!/usr/bin/env python3
"""Compare root-apply's result (host tree + manifests) with the real guest/apply.sh run (dump from run_vm.sh).

usage: compare.py GUEST_DUMP_DIR HOST_TREE BASE.jsonl APPLY.jsonl
  GUEST_DUMP_DIR: guest/m27dump (stat.txt, sha.txt, target.tar)
Checks every path: exists on both sides, type, uid, gid, mode (perm bits), flags, size; every regular file's md5
(dyld caches excepted, they are compared by size); plists that differ in bytes are compared as parsed values, with the
login user's generateduid (random on both sides) normalized. Exit 0 when nothing differs.
"""
import hashlib, io, json, os, plistlib, stat, sys, tarfile

gdir, tree, basef, applyf = sys.argv[1:5]
SKIP_TOP = ('/.fseventsd', '/.Spotlight-V100', '/.Trashes', '/.DocumentRevisions-V100', '/private/var/m27pay',
            '/private/var/m27dump', '/private/var/m27dump.tar')
TYPES = {'Directory': 'd', 'Regular File': 'f', 'Symbolic Link': 'l'}


def skip(p):
    return p == '/' or any(p == s or p.startswith(s + '/') for s in SKIP_TOP)


meta = {}
for f in (basef, applyf):
    for line in open(f):
        if line.strip():
            o = json.loads(line)
            meta[o['path']] = (o['uid'], o['gid'], o['mode'], o.get('flags', 0))

guest = {}
for line in open(os.path.join(gdir, 'stat.txt'), encoding='utf-8', errors='surrogateescape'):
    line = line.rstrip('\n')
    u, g, mode, fl, rest = line.split(' ', 4)
    for tn, tc in TYPES.items():
        if rest.startswith(tn + ' '):
            size, name = rest[len(tn) + 1:].split(' ', 1)
            break
    else:
        tc = '?'; size, name = rest.split(' ', 2)[-2:]
    p = '/' + name[2:] if name.startswith('./') else '/' + name.lstrip('.')
    p = p.rstrip('/') or '/'
    if not skip(p):
        guest[p] = (tc, int(u), int(g), int(mode, 8) & 0o7777, int(fl), int(size))

host = {}
for dp, dns, fns in os.walk(tree):
    for n in dns + fns:
        full = os.path.join(dp, n)
        p = '/' + os.path.relpath(full, tree)
        if skip(p):
            continue
        st = os.lstat(full)
        tc = 'd' if stat.S_ISDIR(st.st_mode) else 'l' if stat.S_ISLNK(st.st_mode) else 'f' if stat.S_ISREG(st.st_mode) else '?'
        u, g, mode, fl = meta.get(p, (0, 0, st.st_mode & 0o7777, 0))
        host[p] = (tc, u, g, mode, fl, st.st_size if tc == 'f' else None)

bad = 0
def report(kind, p, msg=''):
    global bad
    bad += 1
    if bad <= 400:
        print(f'{kind:10} {p} {msg}')

for p in sorted(set(guest) | set(host)):
    if p not in host:
        report('ONLY-GUEST', p, guest[p]); continue
    if p not in guest:
        report('ONLY-HOST', p, host[p]); continue
    gt, ht = guest[p], host[p]
    names = ('type', 'uid', 'gid', 'mode', 'flags')
    d = [f'{n} guest={a if n != "mode" else oct(a)} host={b if n != "mode" else oct(b)}' for n, a, b in zip(names, gt[:5], ht[:5]) if a != b]
    if gt[0] == 'f' and gt[5] != ht[5]:
        d.append(f'size guest={gt[5]} host={ht[5]}')
    if d:
        report('META', p, '; '.join(d))

# contents
gsha = {}
for line in open(os.path.join(gdir, 'sha.txt'), encoding='utf-8', errors='surrogateescape'):
    h, name = line.rstrip('\n').split(' ', 1)   # /sbin/md5 -r: '<md5> <path>' (the helper has no shasum)
    gsha['/' + name[2:]] = h
gtar = {}
with tarfile.open(os.path.join(gdir, 'target.tar')) as tf:
    for m in tf:
        if m.isreg():
            gtar['/' + m.name] = tf.extractfile(m).read()


def norm(v, uid_holder):
    if isinstance(v, dict):
        return {k: (['<UUID>'] if k == 'generateduid' and uid_holder else norm(x, False)) for k, x in v.items()}
    if isinstance(v, list):
        return [norm(x, False) for x in v]
    return v


nplist = 0; nsame = 0
for p, h in sorted(gsha.items()):
    if skip(p) or p not in host or host[p][0] != 'f':
        continue
    full = os.path.join(tree, p[1:])
    data = open(full, 'rb').read()
    if hashlib.md5(data).hexdigest() == h:
        nsame += 1; continue
    g = gtar.get(p)
    if g is None:
        report('CONTENT', p, 'md5 differs (not in target.tar)'); continue
    try:
        gv, hv = plistlib.loads(g), plistlib.loads(data)
    except Exception as e:
        report('CONTENT', p, f'md5 differs, not a plist ({e})'); continue
    nplist += 1
    gfmt = 'binary' if g.startswith(b'bplist00') else 'xml'
    hfmt = 'binary' if data.startswith(b'bplist00') else 'xml'
    # generated UUIDs: the user's own record and the admin group's member list reference a random UUID
    users_rec = '/dslocal/nodes/Default/users/' in p
    gn, hn = norm(gv, users_rec), norm(hv, users_rec)
    if '/groups/' in p and isinstance(gn, dict) and isinstance(hn, dict):
        for x in (gn, hn):
            if 'groupmembers' in x:
                x['groupmembers'] = ['<UUID>' if len(s) == 36 and s.count('-') == 4 and not s.startswith('FFFFEEEE') and not s.startswith('ABCDEFAB') else s for s in x['groupmembers']]
    if gn != hn:
        report('PLIST', p, f'values differ ({gfmt} vs {hfmt}):\n    guest {gn!r}\n    host  {hn!r}')
    elif gfmt != hfmt:
        print(f'{"FORMAT":10} {p} guest {gfmt}, host {hfmt} (same values)')
print(f'\n{len(guest)} guest paths, {len(host)} host paths, {nsame} files byte-identical, {nplist} plists compared by value; {bad} differences')
sys.exit(1 if bad else 0)
