#!/usr/bin/env python3
"""Inventory of every Tahoe (26.x) binary the r273 pipeline puts in the 27.3 root, for NO_TAHOE.md.

usage: no_tahoe_inventory.py WORK RESULTS_TSV OUT_TSV

  WORK         the pipeline work dir (build_root.log, tahoe_x86b/)
  RESULTS_TSV  tools/m27/aot/work/all/results.tsv from batch_standins.py (m27aot on every stand-in), or '-'
  OUT_TSV      one line per stand-in, converted ones (difficulty 0, in pipeline/aot_targets.txt) first, then easiest:
               rank difficulty path kind source tahoe_bytes arm_bytes arm_on_disk weak_imports patches
               aot_status aot_seconds traits
Run on the 27.3 arm64e Mac (reads the arm64e originals at the same paths). Needs otool.
"""
import os, re, struct, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
PIPE = os.path.join(HERE, 'pipeline')

# stand-ins the pipeline patches beyond weak imports (gen_standin_fixes.py, guest/apply.sh)
PATCHES = {
    'System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/WindowServer': 'fix21+fix61 (__info_plist BKTouch services, 27 entitlements)',
    'System/Library/CoreServices/logind': 'fix74 (27 session entitlements)',
    'usr/libexec/diskarbitrationd': 'fix88 (27-ordered MIG routine table, code cave)',
    'System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter': 'fix273cc (5 imports remapped)',
    'usr/libexec/nsurlsessiond': 'fix273ns (5 removed selectors -> nil)',
    'System/Library/PrivateFrameworks/CoreParsec.framework/parsecd': 'fix273pc (Swift import remap)',
    'usr/libexec/rapportd': 'fix273rp (reply-block arity cave, 3 sites)',
    'usr/libexec/init_featureflags': 'fix273c (shell wrapper, exit 0)',
}
# launchd jobs apply.sh disables because the Tahoe stand-in crash-loops on 27.3 API (fix273dd / modelmanagerd)
DISABLED = {
    'System/Library/PrivateFrameworks/IDS.framework/identityservicesd.app/Contents/MacOS/identityservicesd': 'fix273dd job off',
    'System/Library/Messages/iMessageAgent.app/Contents/MacOS/imagent': 'fix273dd job off',
    'usr/libexec/modelmanagerd': 'job off (12 ModelManagerServices APIs)',
    'System/Library/PrivateFrameworks/TextToSpeechVoiceBankingSupport.framework/sirittsd': 'fix273dd job off',
    'System/Library/CoreServices/AirPlayUIAgent.app/Contents/MacOS/AirPlayUIAgent': 'fix273dd job off',
}
TRAITS = [  # (trait, substring of a linked library path)
    ('metal', '/Metal.framework/'), ('swiftui', '/SwiftUI.framework/'), ('swift-conc', 'libswift_Concurrency'),
    ('swift', '/usr/lib/swift/'), ('coreanim', '/QuartzCore.framework/'), ('skylight', '/SkyLight.framework/'),
    ('appkit', '/AppKit.framework/'), ('realitykit', '/RealityKit.framework/'), ('mlcompute', '/CoreML.framework/'),
]
FT = {2: 'exe', 6: 'dylib', 8: 'bundle'}
HARD_NAMES = {  # hand-rated: GPU/compositor core, or known to have never run aot'd
    'WindowServer': 9, 'loginwindow': 6, 'launchd': 7, 'logind': 4, 'ControlCenter': 6, 'NotificationCenter': 6,
    'Spotlight': 6, 'mds': 6, 'mds_stores': 6, 'coreaudiod': 6, 'distnoted': 3, 'cfprefsd': 4, 'opendirectoryd': 5,
    'securityd': 5, 'trustd': 5, 'configd': 5, 'diskarbitrationd': 4, 'kernelmanagerd': 5, 'dyld': 9,
}


def macho_info(p):
    """(filetype, archs) of a Mach-O or None."""
    try:
        with open(p, 'rb') as f:
            d = f.read(4096)
    except OSError:
        return None
    if len(d) < 8:
        return None
    mag = struct.unpack('>I', d[:4])[0]
    cpu = {0x01000007: 'x86_64', 0x0100000c: 'arm64'}
    if mag == 0xcafebabe:
        n = struct.unpack('>I', d[4:8])[0]
        archs, ft = [], None
        for i in range(n):
            ct, cs, off = struct.unpack('>III', d[8 + 20 * i:20 + 20 * i])
            archs.append(cpu.get(ct, hex(ct)) + ('e' if ct == 0x0100000c and cs & 0xff == 2 else ''))
            if ft is None:
                with open(p, 'rb') as f:
                    f.seek(off)
                    h = f.read(16)
                ft = struct.unpack('<I', h[12:16])[0]
        return ft, archs
    if mag in (0xcffaedfe,):
        ct, cs, ft = struct.unpack('<III', d[4:16])
        return ft, [cpu.get(ct, hex(ct)) + ('e' if ct == 0x0100000c and cs & 0xff == 2 else '')]
    return None


def libs(p):
    try:
        r = subprocess.run(['otool', '-arch', 'arm64e', '-L', p], capture_output=True, text=True, timeout=60)
        return r.stdout
    except Exception:
        return ''


def main():
    work, results, out = sys.argv[1:4]
    log = open(os.path.join(work, 'build_root.log')).read().splitlines()
    weak = {}
    for l in log:
        m = re.match(r'weak (\d+) (.+)', l)
        if m:
            weak[m.group(2)] = int(m.group(1))
    items = {l[8:]: 'main' for l in log if l.startswith('standin ')}
    tb = os.path.join(work, 'tahoe_x86b')
    for dp, _d, fs in os.walk(tb):
        for fn in fs:
            a = os.path.join(dp, fn)
            if os.path.islink(a):
                continue
            mi = macho_info(a)
            if mi and 'x86_64' in mi[1]:
                rel = os.path.relpath(a, tb)
                items[rel] = 'overlay' if rel not in items else items[rel] + '+overlay'
    conv = set()
    for l in open(os.path.join(PIPE, 'aot_targets.txt')):
        if l.strip() and not l.lstrip().startswith('#'):
            conv.add(l.strip())
    aot = {}
    if results != '-' and os.path.exists(results):
        for l in open(results):
            f = l.rstrip('\n').split('\t')
            if len(f) >= 4:
                aot[f[0]] = (f[2], f[3], f[4] if len(f) > 4 else '')
    rows = []
    for rel, src in items.items():
        tp = os.path.join(work, 'tahoe_x86', rel)
        if not os.path.exists(tp):
            tp = os.path.join(tb, rel)
        tsz = os.path.getsize(tp) if os.path.exists(tp) else 0
        arm = '/' + rel
        mi = macho_info(arm)
        asz = os.path.getsize(arm) if mi else 0
        kind = FT.get(mi[0], str(mi[0])) if mi else '?'
        if rel.endswith('.appex/Contents/MacOS/' + os.path.basename(rel)):
            kind = 'appex'
        L = libs(arm) if mi else ''
        tr = [t for t, s in TRAITS if s in L]
        st, secs, det = aot.get(rel, ('n/a', '', ''))
        patches = '; '.join(x for x in (PATCHES.get(rel), DISABLED.get(rel)) if x)
        name = os.path.basename(rel)
        # difficulty 1..9
        d = 1
        if asz > 2_000_000: d += 1
        if asz > 10_000_000: d += 1
        if 'swift-conc' in tr: d += 1
        if 'swiftui' in tr: d += 1
        if 'metal' in tr or 'coreanim' in tr: d += 1
        if 'skylight' in tr: d += 1
        if st == 'unsup': d += 2
        if st in ('fail', 'timeout'): d += 3
        if st in ('skip', 'n/a') and mi: d += 2
        if not mi: d = 9
        d = max(d, HARD_NAMES.get(name, 0))
        if rel in conv:
            d = 0  # done: in aot_targets.txt
        rows.append([d, rel, kind, src + ('+converted' if rel in conv else ''), tsz, asz, 'y' if mi else 'n', weak.get(rel, 0), patches, st, secs,
                     ','.join(tr), det[:120]])
    rows.sort(key=lambda r: (r[0], r[5], r[1]))
    with open(out, 'w') as f:
        f.write('rank\tdifficulty\tpath\tkind\tsource\ttahoe_bytes\tarm_bytes\tarm_on_disk\tweak_imports\tpatches'
                '\taot_status\taot_seconds\ttraits\taot_detail\n')
        for i, r in enumerate(rows, 1):
            f.write('\t'.join(str(x) for x in [i] + r) + '\n')
    sys.stderr.write(f'{len(rows)} stand-ins -> {out}\n')


if __name__ == '__main__':
    main()
