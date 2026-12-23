#!/usr/bin/env python3
"""Differential test of m27aot on an arm64 Mac: the same arm64 program natively and translated (under Rosetta).

  run.py --aot target/release/m27aot [--backends cranelift,c] [-j N] [--again N] [--work DIR] [--keep] [name or glob]...

A case is a line of cases.txt or a file in cases/ with a line "difftest: ..." near its top. Fields, shell-quoted:
  flags=...       added to the compile and link of the program (default -O1; swift: -O)
  lib=SRC:NAME    a dylib the program links, built for both architectures: the translated program gets the x86_64 one
  xlib=SRC:NAME   the same, but the translated program gets the arm64 one translated too
  obj=SRC         one more object file
  expected=FILE   what to print, for a program that means nothing natively
  sdkmin=N        the deployment target (default 14)
  backends=...    only these
  known=ID:text   fails today, see KNOWN-ISSUES.md; reported as "known", and as "FIXED?" once it matches
Compared: stdout, the exit code or signal. guard.c, linked into every program, turns a crash into exit code 128 + signal. A native run that isn't the same twice is "unstable" and a bug of the case.
On a mismatch the case is also built for x86_64 and run, which tells whether the difference is the translator's: "plain
x86_64 = native" (m27aot is wrong), "= translated" (Rosetta, the x86_64 libraries or the platform differ), "neither".
Needs the Command Line Tools only (python 3.9)."""
import argparse, concurrent.futures as cf, difflib, fnmatch, glob, os, shlex, shutil, signal, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
AGAIN = 1
EXT = {'.c': 'clang', '.m': 'clang', '.s': 'clang', '.cpp': 'clang++', '.mm': 'clang++', '.swift': 'swiftc'}


class Case:
    def __init__(self, src, spec):
        self.src = src
        self.name = os.path.splitext(os.path.basename(src))[0]
        self.flags, self.libs, self.objs, self.min, self.backends, self.known = None, [], [], '14', None, None
        self.expected = None
        for w in shlex.split(spec):
            k, _, v = w.partition('=')
            if k == 'flags': self.flags = shlex.split(v)
            elif k in ('lib', 'xlib'):
                s, n = v.split(':')
                self.libs.append((os.path.join(os.path.dirname(src), s), n, k == 'xlib'))
            elif k == 'obj': self.objs.append(os.path.join(os.path.dirname(src), v))
            elif k == 'sdkmin': self.min = v
            elif k == 'backends': self.backends = v.split(',')
            elif k == 'known': self.known = v
            elif k == 'expected': self.expected = os.path.join(os.path.dirname(src), v)
            else: raise SystemExit('%s: unknown field %r' % (src, w))


def load():
    out = []
    for l in open(os.path.join(HERE, 'cases.txt')):
        l = l.split('#')[0].strip()
        if l:
            f, _, spec = l.partition(' ')
            out.append(Case(os.path.normpath(os.path.join(HERE, f)), spec))
    for f in sorted(glob.glob(os.path.join(HERE, 'cases', '*'))):
        if os.path.splitext(f)[1] in EXT:
            with open(f) as h:
                for l in [h.readline() for _ in range(40)]:
                    if 'difftest:' in l:
                        out.append(Case(f, l.split('difftest:', 1)[1].strip().rstrip('*/').strip()))
                        break
    return out


class Fail(Exception):
    pass


def sh(cmd, cwd=None):
    r = subprocess.run(cmd, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
    if r.returncode:
        raise Fail('%s: exit %d\n%s' % (' '.join(cmd[:3]) + ' ...', r.returncode, r.stdout.decode(errors='replace')[-1500:]))
    return r.stdout


def guard(arch, d):
    o = os.path.join(d, 'guard.o')
    sh(['clang', '-target', arch + '-apple-macos11', '-w', '-O1', '-c', os.path.join(HERE, 'guard.c'), '-o', o])
    return o


def build(c, arch, d, libs_only=False):
    """The program for one architecture in d, its libraries beside it."""
    os.makedirs(d, exist_ok=True)
    swift = c.src.endswith('.swift')
    tgt = ['-target', '%s-apple-macos%s' % (arch, c.min)]
    link = []
    for s, n, _ in c.libs:
        o = os.path.join(d, n)
        stem = n[3:].split('.')[0]
        if s.endswith('.swift'):
            sh(['swiftc', '-O'] + tgt + ['-emit-library', '-module-name', stem, '-emit-module', '-emit-module-path',
                os.path.join(d, stem + '.swiftmodule'), s, '-o', o, '-Xlinker', '-install_name', '-Xlinker', '@rpath/' + n])
            link += ['-I', d]
        else:
            lang = (c.flags or []) if not swift else []
            keep = [f for i, f in enumerate(lang) if f.startswith(('-std', '-fno-', '-fobjc', '-framework'))
                    or (i and lang[i - 1] == '-framework')]
            sh([EXT[os.path.splitext(s)[1]]] + tgt + ['-w', '-O1', '-dynamiclib', s, '-install_name', '@rpath/' + n, '-o', o] + keep)
        link += ['-L', d, '-l' + stem]
    if libs_only: return None
    objs = [guard(arch, d)]
    for s in c.objs:
        o = os.path.join(d, os.path.basename(s) + '.o')
        sh(['clang'] + tgt + ['-w', '-O2', '-c', s, '-o', o])
        objs.append(o)
    exe = os.path.join(d, c.name)
    flags = c.flags if c.flags is not None else (['-O'] if swift else ['-O1'])
    rpath = ['-Xlinker', '-rpath', '-Xlinker', '@executable_path'] if c.libs else []
    quiet = ['-suppress-warnings'] if swift else ['-w']
    sh([EXT[os.path.splitext(c.src)[1]]] + tgt + quiet + flags + [c.src] + objs + link + rpath + ['-o', exe])
    return exe


def translate(aot, rt, backend, exe, out, work, opt=None):
    cmd = [aot, exe, '-o', out, '--work', work, '--backend', backend, '--jobs', '1']
    if rt: cmd += ['--rt-objs', rt]
    log = sh(cmd).decode(errors='replace')
    shutil.rmtree(work, ignore_errors=True)
    return log


def run(exe, x86=False, timeout=120):
    env = dict(os.environ, MallocNanoZone='0')
    try:
        r = subprocess.run((['arch', '-x86_64'] if x86 else []) + [exe], cwd=os.path.dirname(exe), env=env, timeout=timeout,
                           stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        return r.returncode, r.stdout, r.stderr
    except subprocess.TimeoutExpired as e:
        return 'timeout', e.stdout or b'', e.stderr or b''


def runs(exe, want, n, timeout=120):
    """The translated program n times (a race shows now and then): the first run that differs from want, or the last."""
    for _ in range(n):
        got = run(exe, True, timeout)
        if got[:2] != want[:2]: break
    return got


def code(rc):
    if isinstance(rc, int) and rc < 0:
        try: return signal.Signals(-rc).name
        except ValueError: return 'signal %d' % -rc
    return str(rc) if rc == 'timeout' else 'exit %d' % rc


def diff(a, b, n=14):
    out = []
    if a[0] != b[0]: out.append('  native %s, translated %s' % (code(a[0]), code(b[0])))
    if a[1] != b[1]:
        x, y = (s[1].decode(errors='replace').splitlines() for s in (a, b))
        d = [l for l in difflib.unified_diff(x, y, 'native', 'translated', n=0, lineterm='') if not l.startswith('@@')][2:]
        if len(d) > n:  # both sides of a long one
            minus, plus = [l for l in d if l[0] == '-'], [l for l in d if l[0] == '+']
            d = minus[:max(n // 2, n - len(plus))] + plus[:max(n // 2, n - len(minus))] + d[n:]
        if x and y and len(x) == len(y) and max(map(len, x)) > 200:  # long lines: only the words that differ
            d = ['%s: %s -> %s' % (p.split()[0], u, v) for p, q in zip(x, y) for u, v in zip(p.split(), q.split()) if u != v]
        out += ['  ' + l[:220] for l in d[:n]] + (['  ... %d more' % (len(d) - n)] if len(d) > n else [])
    return '\n'.join(out)


def one(c, aot, rt, backends, top):
    """[(case, backend, verdict, text)]"""
    d = os.path.join(top, c.name)
    todo = [b for b in backends if not c.backends or b in c.backends]
    try:
        arm = build(c, 'arm64', os.path.join(d, 'arm'))
        if c.expected:
            with open(c.expected, 'rb') as f: want = again = (0, f.read(), b'')
        else: want, again = run(arm), run(arm)
    except Fail as e:
        return [(c, '-', 'build', str(e))]
    if want[:2] != again[:2]:
        return [(c, '-', 'unstable', diff(want, again))]
    res = []
    for b in todo:
        x = os.path.join(d, b)
        os.makedirs(x, exist_ok=True)
        try:
            for s, n, xl in c.libs:
                if xl: translate(aot, rt, b, os.path.join(d, 'arm', n), os.path.join(x, n), os.path.join(d, 'w-' + b))
                else:
                    if not os.path.exists(os.path.join(d, 'x86', n)): build(c, 'x86_64', os.path.join(d, 'x86'), True)
                    shutil.copy(os.path.join(d, 'x86', n), x)
            log = translate(aot, rt, b, arm, os.path.join(x, c.name), os.path.join(d, 'w-' + b))
        except Fail as e:
            res.append((c, b, 'known' if c.known else 'translate', str(e)))
            continue
        got = runs(os.path.join(x, c.name), want, AGAIN)
        if got[:2] == want[:2]:
            res.append((c, b, 'FIXED?' if c.known else 'ok', c.known or ''))
            continue
        t = diff(want, got)
        err = got[2].decode(errors='replace').strip().splitlines()
        if err and got[0] != want[0]: t += '\n  stderr: ' + '\n          '.join(l[:220] for l in err[:6])
        uns = [l for l in log.splitlines() if 'unsupported' in l]
        if uns: t += '\n  ' + '\n  '.join(l[:220] for l in uns[:4])
        try:
            p = run(build(c, 'x86_64', os.path.join(d, 'x86')), True)
            t += '\n  plain x86_64 ' + ('= native: m27aot is wrong' if p[:2] == want[:2] else
                                        '= translated: not m27aot' if p[:2] == got[:2] else 'differs from both (%s)' % code(p[0]))
        except Fail:
            t += '\n  (does not build for x86_64)'
        res.append((c, b, 'known' if c.known else 'MISMATCH', (c.known + '\n' if c.known else '') + t))
    return res


def options(p):
    p.add_argument('--aot', required=True)
    p.add_argument('--rt', help='runtime objects (m27aot --build-rt DIR); built here when missing')
    p.add_argument('--backends', default='cranelift')
    p.add_argument('-j', type=int, default=4)
    p.add_argument('--again', type=int, default=1, help='run each translated program this often: races')
    p.add_argument('--work')
    p.add_argument('--keep', action='store_true')


def setup(a):
    global AGAIN
    AGAIN = a.again
    a.aot = os.path.abspath(a.aot)
    top = os.path.abspath(a.work) if a.work else tempfile.mkdtemp(prefix='difftest.')
    os.makedirs(top, exist_ok=True)
    if not a.rt:
        a.rt = os.path.join(top, 'rt')
        if not os.path.isdir(a.rt): sh([a.aot, '--build-rt', a.rt])
    a.rt = os.path.abspath(a.rt)
    return top


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    options(p)
    p.add_argument('names', nargs='*')
    a = p.parse_args()
    top = setup(a)
    cases = [c for c in load() if not a.names or any(fnmatch.fnmatch(c.name, n) for n in a.names)]
    count = {}
    with cf.ThreadPoolExecutor(a.j) as ex:
        for f in [ex.submit(one, c, a.aot, a.rt, a.backends.split(','), top) for c in cases]:
            for c, b, v, t in f.result():
                count[v] = count.get(v, 0) + 1
                print('%-9s %-10s %s' % (v, b, c.name), flush=True)
                if t and v != 'ok': print('  ' + t.strip(), flush=True)
    print('%d cases: %s' % (len(cases), ', '.join('%d %s' % (n, v) for v, n in sorted(count.items()))))
    if not a.keep and not a.work: shutil.rmtree(top)
    sys.exit(1 if set(count) - {'ok', 'known'} else 0)


if __name__ == '__main__':
    main()
