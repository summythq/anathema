#!/usr/bin/env python3
"""Cut a small test root out of the 27.3 main root tar: every directory and symlink, plus the regular files that
guest/apply.sh and inst.sh read, replace, move or edit. Ownership, modes and order are kept (headers copied as is).

usage: subset_root.py LIST_TSV < main.tar > subset.tar      (LIST_TSV = payload aot/list.tsv)
"""
import sys, tarfile

PREFIXES = [
    'System/Library/LaunchDaemons/', 'System/Library/LaunchAgents/', 'Library/LaunchDaemons/',
    'System/Library/CoreServices/UAUPlugins/', 'System/Library/CoreServices/KeyboardSetupAssistant.app/',
    'System/Library/CoreServices/MenuBarAgent.app/', 'System/Library/CoreServices/SystemVersion.plist',
    'System/Library/CoreServices/logind', 'System/Library/CoreServices/ControlCenter.app/Contents/MacOS/',
    'System/Library/Audio/', 'Library/Audio/', 'Library/Preferences/', 'private/var/db/', 'private/etc/kcpassword',
    'Users/', 'System/Installation', 'usr/libexec/init_featureflags', 'usr/libexec/diskarbitrationd',
    'usr/libexec/nsurlsessiond', 'usr/libexec/rapportd', 'System/Library/PrivateFrameworks/CoreParsec.framework/parsecd',
    'System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/WindowServer',
    'System/Library/dyld/', 'System/DriverKit/System/Library/dyld/',
]


def main():
    keep = list(PREFIXES)
    for line in open(sys.argv[1]):
        if '\t' in line:
            keep.append(line.split('\t')[0].strip())
    inp = tarfile.open(fileobj=sys.stdin.buffer, mode='r|')
    out = tarfile.open(fileobj=sys.stdout.buffer, mode='w|', format=tarfile.PAX_FORMAT)
    kept = set(); n = 0
    for m in inp:
        name = m.name[2:] if m.name.startswith('./') else m.name
        take = m.isdir() or m.issym() or any(name.startswith(p) for p in keep)
        if m.islnk():
            t = m.linkname[2:] if m.linkname.startswith('./') else m.linkname
            take = take and t in kept
        if not take:
            continue
        if m.isreg():
            out.addfile(m, inp.extractfile(m))
        else:
            out.addfile(m)
        kept.add(name); n += 1
    out.close()
    print(f'subset: {n} entries', file=sys.stderr)


main()
