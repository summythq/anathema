#!/usr/bin/env python3
"""Build a fix-pass payload that swaps Tahoe stand-ins for their m27aot builds.

    make_swap.py <name> <listfile> [--fix <fix.sh>] [--test <aottest.sh>] [--out DIR]

<listfile> holds one stand-in path per line, relative to the root ("usr/bin/iconv"), as in
work/all/results.tsv. Each one's build is taken from work/all/<flat>.x86. The payload directory
<out>/<name>/ gets:

    pay/bin/NNNN     the recompiled binaries, numbered in list order
    pay/list         "<path><TAB>NNNN" lines (paths may hold spaces)
    pay/apply.sh     keeps every stand-in as <path>.tahoe-standin (once), installs the build with the
                     stand-in's mode and owner, and prints what it did
    pay/revert.sh    puts the stand-ins back
    pay/aottest.sh   the --test script, if given
    pay/unswap       --unswap paths: their stand-ins go back and they leave the earlier lists
    pay/add          --add files: "<path><TAB>NNNN" new files with no stand-in (recompiled arm-only cache
                     dylibs); apply installs them 0755 root:wheel only where nothing is there, revert removes them
    <name>.img       fix.sh padded to 1 MiB, then pay.tar padded to a MiB multiple (the inst disk)

Nothing here is committed: the payload holds Apple binaries.
"""
import argparse, os, re, shutil, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
ALL = os.path.join(HERE, 'work', 'all')

APPLY = r'''#!/bin/sh
# {name}: swap {n} Tahoe stand-ins for their m27aot builds. Stand-ins are kept as X.tahoe-standin.
# revert: revert.sh in this payload (or mv X.tahoe-standin X for each path in list).
MP=$1; W=$(dirname $0)
ok=0; miss=0
while IFS='	' read -r R F; do
	D="$MP/$R"
	if [ ! -f "$D" ] && [ ! -f "$D.tahoe-standin" ]; then echo "missing $R"; miss=$((miss+1)); continue; fi
	[ -f "$D.tahoe-standin" ] || /bin/mv "$D" "$D.tahoe-standin"
	M=$(/usr/bin/stat -f %Lp "$D.tahoe-standin"); O=$(/usr/bin/stat -f %u:%g "$D.tahoe-standin")
	/bin/cp "$W/bin/$F" "$D.aotnew" && /bin/chmod $M "$D.aotnew" && /usr/sbin/chown $O "$D.aotnew" && /bin/mv -f "$D.aotnew" "$D" && ok=$((ok+1))
done < $W/list
echo "swapped $ok, missing $miss"
[ -f $W/add ] && while IFS='	' read -r R F; do D="$MP/$R"
	if [ -e "$D" ] && [ ! -f "$D.aotadded" ]; then echo "exists, not added: $R"; continue; fi
	/bin/mkdir -p "$(dirname "$D")" && /bin/cp "$W/bin/$F" "$D" && /bin/chmod 755 "$D" && /usr/sbin/chown 0:0 "$D" && : > "$D.aotadded" && echo "added $R"
done < $W/add
[ -f $W/unswap ] && while IFS= read -r R; do D="$MP/$R"; [ -f "$D.tahoe-standin" ] && /bin/mv -f "$D.tahoe-standin" "$D" && echo "kept stand-in $R" && /usr/bin/sed -i '' "\#^$R	#d" $MP/usr/local/aot/list.* ; done < $W/unswap
[ -f $W/aottest.sh ] && /bin/cp $W/aottest.sh $MP/usr/local/aot/aottest.sh && /bin/chmod 755 $MP/usr/local/aot/aottest.sh
/bin/cp $W/list $MP/usr/local/aot/list.{name}
/bin/rm -f $MP/tmp/m27aot.log $MP/private/tmp/m27aot.log $MP/usr/local/aot/watch.* $MP/usr/local/aot/trace.*
echo "{name} installed"
/bin/sync
'''

REVERT = r'''#!/bin/sh
# put the Tahoe stand-ins of {name} back
MP=$1; W=$(dirname $0)
while IFS='	' read -r R F; do
	D="$MP/$R"
	[ -f "$D.tahoe-standin" ] && /bin/mv -f "$D.tahoe-standin" "$D" && echo "reverted $R"
done < $W/list
[ -f $W/add ] && while IFS='	' read -r R F; do D="$MP/$R"
	[ -f "$D.aotadded" ] && /bin/rm -f "$D" "$D.aotadded" && echo "removed $R"
done < $W/add
/bin/sync
'''


def flat(rel):
    return re.sub(r'[^A-Za-z0-9._-]', '_', rel)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('name')
    ap.add_argument('listfile')
    ap.add_argument('--fix', default=os.path.expanduser('~/aiyansclaude-work/m27/aot28/fix.sh'))
    ap.add_argument('--test')
    ap.add_argument('--unswap', help='paths whose stand-in goes back (a build that cannot run), one per line')
    ap.add_argument('--add', help='"<root path><TAB><built file>" lines: new files to install (no stand-in)')
    ap.add_argument('--out', default=os.path.expanduser('~/aiyansclaude-work/m27'))
    a = ap.parse_args()
    rels = [l.strip().lstrip('/') for l in open(a.listfile) if l.strip()]
    d = os.path.join(a.out, a.name)
    pay = os.path.join(d, 'pay')
    if os.path.exists(pay):
        sys.exit(f'{pay} exists')
    os.makedirs(os.path.join(pay, 'bin'))
    with open(os.path.join(pay, 'list'), 'w') as lf:
        for i, r in enumerate(rels):
            src = os.path.join(ALL, flat(r) + '.x86')
            if not os.path.exists(src):
                sys.exit(f'no build for {r}')
            short = f'{i:04d}'  # ustar names stop at 100 bytes
            shutil.copy2(src, os.path.join(pay, 'bin', short))
            lf.write(f'{r}\t{short}\n')
    if a.add:
        with open(os.path.join(pay, 'add'), 'w') as af:
            for j, l in enumerate(x for x in open(a.add) if x.strip()):
                r, src = l.rstrip('\n').split('\t')
                short = f'a{j:03d}'
                shutil.copy2(src, os.path.join(pay, 'bin', short))
                af.write(f"{r.lstrip('/')}\t{short}\n")
    for fn, body in (('apply.sh', APPLY), ('revert.sh', REVERT)):
        p = os.path.join(pay, fn)
        open(p, 'w').write(body.replace('{name}', a.name).replace('{n}', str(len(rels))))
        os.chmod(p, 0o755)
    if a.unswap:
        shutil.copy2(a.unswap, os.path.join(pay, 'unswap'))
    if a.test:
        shutil.copy2(a.test, os.path.join(pay, 'aottest.sh'))
        os.chmod(os.path.join(pay, 'aottest.sh'), 0o755)
    shutil.copy2(a.fix, os.path.join(d, 'fix.sh'))
    tar = os.path.join(d, 'pay.tar')
    subprocess.run(['tar', '-cf', tar, '--format', 'ustar', '.'], cwd=pay, check=True,
                   env=dict(os.environ, COPYFILE_DISABLE='1'))
    f = open(os.path.join(d, 'fix.sh'), 'rb').read().ljust(1 << 20, b'\0')
    p = open(tar, 'rb').read()
    p = p.ljust(-(-len(p) // (1 << 20)) * (1 << 20), b'\0')
    open(os.path.join(d, a.name + '.img'), 'wb').write(f + p)
    print(f'{d}/{a.name}.img: {len(rels)} binaries, {(len(f) + len(p)) >> 20} MiB')


if __name__ == '__main__':
    main()
