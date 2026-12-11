#!/usr/bin/env python3
"""Regenerate the patched Tahoe stand-ins the fix passes installed as prebuilt binaries.

usage: gen_standin_fixes.py TAHOE_X86_DIR OUTDIR

  ControlCenter  (fix273cc) the Tahoe ControlCenter, x86_64 slice, with the five imports 27.3's ControlCenter.framework
                 and ChronoUIServices dropped remapped to ones it still has (tools/m27/fixes/fix273cc-remap.py).
                 Weak NULL binds made it crash on launch, so no status items (clock, Control Center) were placed.
Needs lipo, codesign and clang (Xcode command line tools).
"""
import os, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
FIXES = os.path.normpath(os.path.join(HERE, '..', '..', 'fixes'))


def run(*a, **k):
    return subprocess.run(list(a), check=True, **k)


def controlcenter(tahoe, out):
    o = os.path.join(out, 'ControlCenter')
    thin = o + '.thin'
    run('lipo', '-thin', 'x86_64', os.path.join(tahoe, 'System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter'),
        '-output', thin)
    run(sys.executable, os.path.join(FIXES, 'fix273cc-remap.py'), thin, o)
    os.remove(thin)
    run('codesign', '-f', '-s', '-', '--preserve-metadata=identifier,entitlements,requirements,flags', o)
    os.chmod(o, 0o755)


def thin_patch_sign(src, o, patch_args):
    # lipo the x86_64 slice, run one tools/m27/fixes script on it, re-sign keeping identity and entitlements
    thin = o + '.thin'
    run('lipo', '-thin', 'x86_64', src, '-output', thin)
    run(sys.executable, *[a.replace('THIN', thin).replace('OUT', o) for a in patch_args])
    os.remove(thin)
    run('codesign', '-f', '-s', '-', '--preserve-metadata=identifier,entitlements,requirements,flags', o)
    os.chmod(o, 0o755)


def main():
    tahoe, out = sys.argv[1], sys.argv[2]
    os.makedirs(out, exist_ok=True)
    controlcenter(tahoe, out)
    print('stand-in fixes written to', out)


if __name__ == '__main__':
    main()
