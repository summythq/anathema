#!/usr/bin/env python3
"""Write src/swiftpk_db.rs: imported Swift functions whose arm64 stack arguments are packed.

usage: gen_swiftpk.py NAMES_FILE [MODULE=PATH ...]
NAMES_FILE lists imported symbol names, one per line (leading underscore optional), e.g. every `nm -u` of
the binaries to recompile. MODULE=PATH names the image of a Swift module that is not a framework in the
usual places (one inside an app bundle, or a test dylib).

Apple arm64 packs stack arguments at their natural alignment; x86_64 gives each its own 8-byte slot. The
generic bridge copies 8-byte words, so a Bool/Int16/Int32/Float past x7 arrives wrong. A Swift signature's
lowering depends on its types' layouts, which private frameworks do not publish, so this reads it from the
callees themselves:
  - every candidate (a non-generic function with 7+ parameters) is looked up with dlsym in an arm64 and an
    x86_64 helper process (Mac Catalyst helpers for iOSSupport modules), and its first 2 KiB dumped;
  - the x86_64 callee's loads from [rbp+16+8j] give each x86 stack slot's width (slots 0 and 1 hold arm
    x6/x7, so slot j>=2 is arm stack argument j-2); a 16-byte vector load reads two slots;
  - the arm64 callee's loads from [x29+16+k] give the arm offsets it reads;
  - argument sizes the x86 callee leaves unread are searched over (1/2/4/8). A function is kept only if
    every consistent assignment puts each read argument at the same arm offset, and that layout differs
    from the word copy.
Run it on the host whose dyld caches match the recompile targets.
"""
import itertools, json, os, re, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
NARROW_OK = 9  # most unread argument sizes to search over (4**9 layouts)

DUMP_C = r'''
#include <dlfcn.h>
#include <stdio.h>
#include <string.h>
int main(int argc, char **argv) {
  FILE *f = fopen(argv[1], "r");
  char line[8192];
  const char *dirs[] = {"/System/Library/PrivateFrameworks/%s.framework/%s", "/System/Library/Frameworks/%s.framework/%s",
                        "/System/iOSSupport/System/Library/PrivateFrameworks/%s.framework/%s",
                        "/System/iOSSupport/System/Library/Frameworks/%s.framework/%s", "/usr/lib/swift/lib%s.dylib",
                        "/usr/lib/lib%s.dylib"};
  while (fgets(line, sizeof line, f)) {
    line[strcspn(line, "\n")] = 0;
    char *mod = strchr(line, '\t');
    if (!mod) continue;
    *mod++ = 0;
    char *path = strchr(mod, '\t');
    if (path) { *path++ = 0; dlopen(path, RTLD_LAZY); }
    for (unsigned i = 0; i < sizeof dirs / sizeof *dirs; i++) {
      char p[1024];
      snprintf(p, sizeof p, dirs[i], mod, mod);
      if (dlopen(p, RTLD_LAZY | RTLD_NOLOAD) || dlopen(p, RTLD_LAZY)) break;
    }
    unsigned char *a = dlsym(RTLD_DEFAULT, line);
    if (!a) { printf("%s\tnone\n", line); continue; }
    a = (unsigned char *)((unsigned long)a & 0x0000ffffffffffffUL);
    printf("%s\t", line);
    for (int i = 0; i < 2048; i++) printf("%02x", a[i]);
    printf("\n");
    fflush(stdout);
  }
}
'''


def split_top(s):
    out, d, cur = [], 0, ''
    for ch in s:
        d += ch in '([<'
        d -= ch in ')]>'
        if ch == ',' and d == 0:
            out.append(cur.strip())
            cur = ''
        else:
            cur += ch
    return out + ([cur.strip()] if cur.strip() else [])


def params(d):
    i = d.find('(')
    if i < 0:
        return None
    depth = 0
    for j in range(i, len(d)):
        depth += d[j] == '('
        depth -= d[j] == ')'
        if d[j] == ')' and depth == 0:
            return d[i + 1:j]


def candidates(names):
    sw = sorted({n.strip().lstrip('_') for n in names if n.strip().lstrip('_').startswith('$s')})
    dm = subprocess.run(['swift', 'demangle'], input='\n'.join(sw), capture_output=True, text=True).stdout.split('\n')
    out = []
    for n, d in zip(sw, dm):
        if any(k in d for k in ('metadata', 'witness', 'descriptor', 'conformance', 'getter', 'setter', 'modify',
                                ' thunk', '<')):
            continue
        p = params(d)
        if p is not None and len(split_top(p)) >= 7:
            out.append((n, re.split(r'[.(]', d.replace('dispatch thunk of ', ''), maxsplit=1)[0]))
    return out


def dump(work, rows, paths):
    cat = {m for _, m in rows if os.path.isdir(f'/System/iOSSupport/System/Library/PrivateFrameworks/{m}.framework')
           or os.path.isdir(f'/System/iOSSupport/System/Library/Frameworks/{m}.framework')}
    src = os.path.join(work, 'dump.c')
    open(src, 'w').write(DUMP_C)
    bins = {}
    for arch in ('arm64', 'x86_64'):
        for c, tgt in ((False, f'{arch}-apple-macos14'), (True, f'{arch}-apple-ios17.0-macabi')):
            b = os.path.join(work, f'dump_{arch}_{int(c)}')
            subprocess.run(['clang', '-w', '-target', tgt, src, '-o', b], check=True)
            subprocess.run(['codesign', '-f', '-s', '-', b], capture_output=True)
            bins[arch, c] = b
    import glob
    for m in {m for _, m in rows} - set(paths):
        g = glob.glob(f'/System/Applications/*.app/Contents/Frameworks/{m}.framework/{m}') + \
            glob.glob(f'/System/Applications/*/*.app/Contents/Frameworks/{m}.framework/{m}')
        if g:
            paths[m] = g[0]
    out = {'arm64': {}, 'x86_64': {}}
    mods = {}
    for n, m in rows:
        mods.setdefault(m, []).append(n)
    for m, ns in mods.items():
        lst = os.path.join(work, 'one.tsv')
        open(lst, 'w').writelines(f'{n}\t{m}' + (f'\t{paths[m]}' if m in paths else '') + '\n' for n in ns)
        for arch in out:
            cmd = [bins[arch, m in cat], lst]
            if arch == 'x86_64':
                cmd = ['arch', '-x86_64'] + cmd
            try:
                r = subprocess.run(cmd, capture_output=True, text=True, timeout=120)
            except subprocess.TimeoutExpired:
                print(f'{m}: {arch} dump timed out', file=sys.stderr)
                continue
            if r.returncode:
                print(f'{m}: {arch} dump exited {r.returncode} (an initializer refused to load)', file=sys.stderr)
            for l in r.stdout.splitlines():
                n, h = l.split('\t')
                if h != 'none':
                    out[arch][n] = bytes.fromhex(h)
    return out


def disasm(work, arch, code):
    """One object per function: x86 disassembly of the bytes past a function's end can run over the next
    label and lose it."""
    import concurrent.futures as cf
    t = 'arm64e' if arch == 'arm64' else arch

    def one(item):
        i, (n, b) = item
        asm, obj = os.path.join(work, f'{arch}{i}.s'), os.path.join(work, f'{arch}{i}.o')
        open(asm, 'w').write('\t.text\n' + ''.join('\t.byte ' + ','.join(str(x) for x in b[k:k + 16]) + '\n'
                                                   for k in range(0, len(b), 16)))
        subprocess.run(['clang', '-c', '-arch', t, asm, '-o', obj], check=True)
        dis = subprocess.run(['otool', '-tv', '-arch', t, obj], capture_output=True, text=True).stdout
        return n, [l.split('\t', 1)[-1] for l in dis.splitlines()[2:]]

    with cf.ThreadPoolExecutor(8) as ex:
        return dict(ex.map(one, enumerate(sorted(code.items()))))


def until_ret(ins, rets):
    out = []
    for i in ins:
        out.append(i)
        if i.split('\t')[0].strip() in rets:
            break
    return out


XW = {'b': 1, 'w': 2, 'l': 4, 'q': 8}


def x86_loads(ins):
    r = {}
    for i in until_ret(ins, ('retq',)):
        p = i.split('\t')
        if len(p) < 2:
            continue
        mn = p[0].strip()
        m = re.search(r'(-?0x[0-9a-f]+)\(%rbp\)', p[1])
        if not m or int(m.group(1), 16) < 16:
            continue
        ops = p[1].split(', ')
        mi = [k for k, o in enumerate(ops) if o.endswith('(%rbp)')][0]
        if mi == len(ops) - 1 and len(ops) > 1 and not mn.startswith(('cmp', 'test', 'bt')):
            continue  # a store
        if mn.startswith('lea'):
            continue
        off = int(m.group(1), 16)
        if re.match(r'v?mov(aps|ups|apd|upd|dqa|dqu)$', mn):
            # two words in one vector load (a String): both slots are read
            r[off], r[off + 8] = 8, 8
            continue
        if mn.startswith('pinsr'):
            w = {'b': 1, 'w': 2, 'd': 4, 'q': 8}[mn[5]]
        elif mn == 'movss':
            w = 4
        elif mn == 'movsd':
            w = 8
        elif re.match(r'mov[sz][bw][lqw]$', mn):
            w = XW[mn[4]]
        elif mn[-1] in XW:
            w = XW[mn[-1]]
        else:
            w = 8
        r[off] = max(r.get(off, 0), w)
    return r


AW = {'ldrb': 1, 'ldurb': 1, 'ldrsb': 1, 'ldursb': 1, 'ldrh': 2, 'ldurh': 2, 'ldrsh': 2, 'ldursh': 2, 'ldrsw': 4,
      'ldursw': 4}


def arm_loads(ins):
    def rw(s):
        return {'x': 8, 'd': 8, 'w': 4, 's': 4, 'q': 16, 'h': 2}.get(s[0], 1)
    r = {}
    for i in until_ret(ins, ('ret', 'retab')):
        p = i.split('\t')
        if len(p) < 2 or not p[0].strip().startswith('ld'):
            continue
        mn = p[0].strip()
        m = re.search(r'\[x29, #(0x[0-9a-f]+)\]', p[1])
        if not m or int(m.group(1), 16) < 16:
            continue
        off = int(m.group(1), 16) - 16
        regs = p[1].split(', ')
        if mn in AW:
            r[off] = AW[mn]
        elif mn in ('ldp', 'ldnp', 'ldpsw'):
            w = 4 if mn == 'ldpsw' else rw(regs[0])
            for k in range(2 if w < 16 else 4):
                r[off + k * min(w, 8)] = min(w, 8)
        else:
            w = rw(regs[0])
            if w == 16:
                r[off], r[off + 8] = 8, 8
            else:
                r[off] = w
    return r


def layout(xins, ains):
    stk = {(o - 16) // 8 - 2: w for o, w in x86_loads(xins).items() if (o - 16) % 8 == 0 and (o - 16) // 8 >= 2}
    if not stk:
        return None
    al = arm_loads(ains)
    cands = [[stk[k]] if k in stk else [1, 2, 4, 8] for k in range(max(stk) + 1)]
    if sum(len(c) > 1 for c in cands) > NARROW_OK:
        return 'ambiguous'
    used = sorted(stk)
    found = set()
    for combo in itertools.product(*cands):
        off, pos = 0, []
        for sz in combo:
            off = (off + sz - 1) // sz * sz
            pos.append(off)
            off += sz
        at = dict(zip(pos, combo))
        if all(o in at and at[o] == w for o, w in al.items() if o < off):
            found.add(tuple((k + 2, pos[k], combo[k]) for k in used))
    if len(found) != 1:
        return 'ambiguous'
    lay = found.pop()
    return None if all(o == 8 * (s - 2) for s, o, _ in lay) else lay


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    paths = dict(a.split('=', 1) for a in sys.argv[2:])
    rows = candidates(open(sys.argv[1]))
    with tempfile.TemporaryDirectory(prefix='swiftpk-') as work:
        code = dump(work, rows, paths)
        both = set(code['arm64']) & set(code['x86_64'])
        X = disasm(work, 'x86_64', {n: code['x86_64'][n] for n in both})
        A = disasm(work, 'arm64', {n: code['arm64'][n] for n in both})
    tbl, amb = [], []
    for n in sorted(both):
        lay = layout(X.get(n, []), A.get(n, []))
        if lay == 'ambiguous':
            amb.append(n)
        elif lay:
            tbl.append((n, lay))
    with open(os.path.join(HERE, 'src', 'swiftpk_db.rs'), 'w') as f:
        f.write('//! Swift imports whose arm64 stack arguments are packed: (x86 stack slot, arm stack offset, size) per\n')
        f.write("//! argument, read from the arm64 and x86_64 callees' own stack loads. Generated by gen_swiftpk.py.\n")
        f.write('pub const SWIFT_PK: &[(&str, &[(u16, u16, u16)])] = &[\n')
        for n, lay in tbl:
            f.write(f'    ("{n}", &[{", ".join(f"({s}, {o}, {z})" for s, o, z in lay)}]),\n')
        f.write('];\n')
    print(f'{len(rows)} candidates, {len(both)} found in both caches, {len(tbl)} packed, {len(amb)} ambiguous '
          f'-> src/swiftpk_db.rs', file=sys.stderr)
    for n in amb:
        print('ambiguous', n, file=sys.stderr)


if __name__ == '__main__':
    main()
