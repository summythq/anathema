#!/usr/bin/env python3
"""Make the kext overrides the 27.3 kernel collection needs (port of rift/mkovr.py).

usage: gen_kext_overrides.py OUTDIR EXT_DIR_27_3 EXT_DIR_TAHOE [NAME...]   (default: all of WANT)

For each bundle id below, copy the matching kext into OUTDIR/<name>.kext (AppleGPUWrangler and
everything from the 27.3 KDK; the Tahoe 25G342 KDK is only the fallback) and rename the import IOUserClient::copyClientEntitlement to OSBoolean::withBoolean (zero padded
to the same length), so the kext loads without the entitlement check. A flat kext (Info.plist and executable
at the top) is turned into Contents/{Info.plist,version.plist,MacOS/<exe>} like the known-good overrides.
"""
import glob, os, plistlib, shutil, sys

OLD = b'__ZN12IOUserClient21copyClientEntitlementEP4taskPKc\0'
NEW = b'__ZN9OSBoolean11withBooleanEb\0'
NEW = NEW + b'\0' * (len(OLD) - len(NEW))
# bundle id -> (name, index of the preferred dir: 0 = 27.3 KDK (all of them since NO_TAHOE), 1 = Tahoe KDK)
WANT = {
    # not lifs: it gives its port to whichever client has com.apple.private.LiveFS.setmachport (fskitd) and drops
    # the port when such a client exits. with every check answered yes, each FSKit module counted as fskitd, the
    # first module to exit cleared fskitd's port, and every FSKit mount after it failed with EIO. the AMFI
    # stand-in reads the real entitlements, so lifs runs unmodified
    'com.apple.iokit.CoreAnalyticsFamily': ('CoreAnalyticsFamily', 0),
    'com.apple.iokit.IOHIDFamily': ('IOHIDFamily', 0),
    'com.apple.iokit.IOGraphicsFamily': ('IOGraphicsFamily', 0),
    'com.apple.AppleGPUWrangler': ('AppleGPUWrangler', 0),
    'com.apple.AppleGraphicsDeviceControl': ('AppleGraphicsDeviceControl', 0),
    'com.apple.iokit.IOAcceleratorFamily2': ('IOAcceleratorFamily2', 0),
    # only used with M27_NET=1: IONetworkStackUserClient needs com.apple.networking.ionetworkstack.user-client
    'com.apple.iokit.IONetworkingFamily': ('IONetworkingFamily', 0),
    # only used with M27_HDA=1: IOAudioEngineUserClient needs com.apple.private.audio.driver-host (coreaudiod has it)
    'com.apple.iokit.IOAudioFamily': ('IOAudioFamily', 0),
}


def find(ext_dir, bid):
    for ip in sorted(glob.glob(ext_dir + '/**/Info.plist', recursive=True)):
        if not (ip.endswith('.kext/Contents/Info.plist') or ip.endswith('.kext/Info.plist')):
            continue
        try:
            with open(ip, 'rb') as f:
                p = plistlib.load(f)
        except Exception:
            continue
        if p.get('CFBundleIdentifier') == bid:
            return ip[:ip.rindex('.kext/') + 5]
    return None


def main():
    if len(sys.argv) < 4:
        sys.exit(__doc__)
    out, dirs, only = sys.argv[1], sys.argv[2:4], sys.argv[4:]
    os.makedirs(out, exist_ok=True)
    for bid, (name, pref) in WANT.items():
        if only and name not in only:
            continue
        order = [dirs[pref], dirs[1 - pref]]
        src = next((s for s in (find(d, bid) for d in order) if s), None)
        if src is None:
            sys.exit('bundle %s not found in %s' % (bid, ' or '.join(order)))
        dst = os.path.join(out, name + '.kext')
        if os.path.exists(dst):
            shutil.rmtree(dst)
        shutil.copytree(src, dst)
        if not os.path.isdir(dst + '/Contents'):
            with open(dst + '/Info.plist', 'rb') as f:
                ex = plistlib.load(f)['CFBundleExecutable']
            os.makedirs(dst + '/Contents/MacOS')
            os.rename(dst + '/Info.plist', dst + '/Contents/Info.plist')
            if os.path.exists(dst + '/version.plist'):
                os.rename(dst + '/version.plist', dst + '/Contents/version.plist')
            os.rename(dst + '/' + ex, dst + '/Contents/MacOS/' + ex)
        with open(dst + '/Contents/Info.plist', 'rb') as f:
            ex = plistlib.load(f)['CFBundleExecutable']
        exe = dst + '/Contents/MacOS/' + ex
        with open(exe, 'rb') as f:
            d = f.read()
        n = d.count(OLD)
        with open(exe, 'wb') as f:
            f.write(d.replace(OLD, NEW))
        print('%s %s renamed %d' % (bid, src, n))


main()
