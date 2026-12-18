#!/usr/bin/env python3
"""Recompile the real 27 executables behind every Tahoe stand-in with m27aot.

Inputs: the stand-in trees (tahoe_x86/, tahoe_x86b/ under ~/aiyansclaude-work/m27 or $STANDINS) and the
arm64e originals at the same paths on this (27) host. Outputs go to work/all/: <flat>.x86 and <flat>.map per
binary, plus results.tsv with one line per stand-in:

    path  kind  status  seconds  detail

ORDER=size builds the smallest originals first (default: path order). EXTRA=FILE adds root-relative paths (one per
line, e.g. the arm-only binaries build_root.py drops), ONLY_EXTRA=1 builds just those, OUT=DIR moves the outputs.

status: ok, unsup (built, but some instructions are lifted as traps), fail (m27aot error), skip (not a
recompile candidate: dyld, or no readable 27 original). Executables, dylibs and bundles are built. Never commit anything under work/.
"""
import concurrent.futures as cf, json, os, re, struct, subprocess, sys, tempfile, time, shutil

HERE = os.path.dirname(os.path.abspath(__file__))
# these builds may run on another PC: never FMA3, whatever the environment says
os.environ['M27AOT_X86_FMA'] = '0'
AOT = os.path.join(HERE, 'target', 'release', 'm27aot')
OUT = os.environ.get('OUT') or os.path.join(HERE, 'work', 'all')
STANDINS = os.environ.get('STANDINS', os.path.expanduser('~/aiyansclaude-work/m27'))
FT = {2: 'exe', 6: 'dylib', 7: 'dyld', 8: 'bundle'}


def macho(p):
    """(filetype, [arch names]) or None."""
    try:
        with open(p, 'rb') as f:
            d = f.read(4096)
            mag = struct.unpack('>I', d[:4])[0]
            if mag == 0xcafebabe:
                n = struct.unpack('>I', d[4:8])[0]
                archs = [struct.unpack('>5I', d[8 + 20 * i:28 + 20 * i]) for i in range(n)]
                f.seek(archs[0][2])
                ft = struct.unpack('<I', f.read(16)[12:16])[0]
                cpus = [(a[0], a[1] & 0xff) for a in archs]
            elif mag == 0xcffaedfe:
                ct, cs, ft = struct.unpack('<III', d[4:16])
                cpus = [(ct, cs & 0xff)]
            else:
                return None
    except (OSError, struct.error, IndexError):
        return None
    names = [{0x1000007: 'x86_64', 0x100000c: 'arm64e' if cs == 2 else 'arm64'}.get(ct, hex(ct)) for ct, cs in cpus]
    return FT.get(ft, str(ft)), names


def inventory():
    rows = {}
    for src in ('tahoe_x86', 'tahoe_x86b'):
        base = os.path.join(STANDINS, src)
        for dp, _, fn in os.walk(base):
            for f in fn:
                p = os.path.join(dp, f)
                if os.path.islink(p):
                    continue
                t = macho(p)
                if t:
                    rel = os.path.relpath(p, base)
                    rows[rel] = (t[0], macho('/' + rel))
    extra = os.environ.get('EXTRA')  # a file of root-relative paths to build too (e.g. build_root.log's dropped ones)
    if extra:
        for l in open(extra):
            rel = l.strip()
            if rel and not rel.startswith('#'):
                o = macho('/' + rel)
                rows[rel] = (o[0] if o else 'missing', o)
    if os.environ.get('ONLY_EXTRA'):
        keep = {l.strip() for l in open(extra) if l.strip()}
        rows = {k: v for k, v in rows.items() if k in keep}
    return rows


def flat(rel):
    return re.sub(r'[^A-Za-z0-9._-]', '_', rel)


def build(rel):
    t0 = time.time()
    name = flat(rel)
    orig = '/' + rel
    with tempfile.TemporaryDirectory(prefix='aotb-') as wd:
        ents = os.path.join(wd, 'ents.plist')
        e = subprocess.run(['codesign', '-d', '--entitlements', '-', '--xml', orig], capture_output=True)
        args = [AOT, orig, '-o', os.path.join(OUT, name + '.x86'), '--work', os.path.join(wd, 'w'), '--jobs', '4']
        if e.returncode == 0 and e.stdout.strip().startswith(b'<'):
            open(ents, 'wb').write(e.stdout)
            args += ['--entitlements', ents]
        env = dict(os.environ, AOT_MAPFILE=os.path.join(OUT, name + '.map'))
        try:
            r = subprocess.run(args, capture_output=True, text=True, env=env, timeout=1800)
            log = r.stderr
            rc = r.returncode
        except subprocess.TimeoutExpired:
            log, rc = 'timeout', -1
    dt = time.time() - t0
    if rc != 0 or not os.path.exists(os.path.join(OUT, name + '.x86')):
        err = [l for l in log.splitlines() if 'error' in l.lower()] or log.splitlines()[-1:] or ['?']
        return rel, 'fail', dt, err[-1][:300]
    m = re.search(r'unsupported instruction kinds \(lifted as traps\): (\{.*\})', log)
    if m and m.group(1) != '{}':
        return rel, 'unsup', dt, m.group(1)[:300]
    return rel, 'ok', dt, ''


def main():
    os.makedirs(OUT, exist_ok=True)
    rows = inventory()
    only = set(sys.argv[1:])
    res = os.path.join(OUT, 'results.tsv')
    done = {}
    if os.path.exists(res):
        for l in open(res):
            p = l.rstrip('\n').split('\t')
            if len(p) >= 3:
                done[p[0]] = l
    todo, out = [], open(res, 'a')
    for rel, (kind, orig) in sorted(rows.items()):
        if only and rel not in only:
            continue
        if rel in done and not only:
            continue
        if kind == 'dyld':
            out.write(f'{rel}\t{kind}\tskip\t0\tdyld runs before libSystem exists; the m27aot runtime needs libSystem\n')
        elif kind not in ('exe', 'dylib', 'bundle'):
            out.write(f'{rel}\t{kind}\tskip\t0\tunsupported Mach-O type\n')
        elif not orig:
            out.write(f'{rel}\t{kind}\tskip\t0\tno 27 original on this host\n')
        elif 'arm64e' not in orig[1] and 'arm64' not in orig[1]:
            out.write(f'{rel}\t{kind}\tskip\t0\toriginal has no arm64 slice ({",".join(orig[1])})\n')
        else:
            todo.append((rel, kind))
    out.flush()
    if os.environ.get('ORDER') == 'size':  # smallest arm64e original first: the easy ones land early
        todo.sort(key=lambda t: os.path.getsize('/' + t[0]))
    print(f'{len(rows)} stand-ins, {len(todo)} to build', file=sys.stderr)
    with cf.ThreadPoolExecutor(int(os.environ.get('PAR', '3'))) as ex:
        kinds = dict(todo)
        for rel, st, dt, detail in ex.map(build, [r for r, _ in todo]):
            out.write(f'{rel}\t{kinds[rel]}\t{st}\t{dt:.0f}\t{detail}\n')
            out.flush()
            print(f'{st:5} {dt:5.0f}s {rel} {detail[:120]}', file=sys.stderr)


if __name__ == '__main__':
    main()
