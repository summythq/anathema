#!/usr/bin/env python3
"""Regenerate the three patched Tahoe stand-ins the fix passes installed as prebuilt binaries.

usage: gen_standin_fixes.py TAHOE_X86_DIR OUTDIR

  WindowServer   (fix21 + fix61) the Tahoe WindowServer launcher, x86_64 slice, with BKTouchStream, BKTouchEvents and
                 BKTouchDeliveryObservation added to BSServiceDomains/BKSHIDServices/Services in its embedded
                 __TEXT,__info_plist (27's SkyLight registers them; BoardServices asserts without), re-signed ad hoc
                 with the entitlements of this Mac's own (27.3, arm64e) WindowServer (off the Mac: the one in
                 $SRC_ROOT, the tree 05-src-portable.sh extracts).
  logind         (fix74) the Tahoe logind, x86_64 slice, re-signed ad hoc with 27's logind entitlements
                 (tools/m27/fixes/fix74-logind.ent).
  diskarbitrationd (fix88) the Tahoe diskarbitrationd with a 27-ordered MIG routine table
                 (tools/m27/fixes/fix88-patch-da.py).
  ControlCenter  (fix273cc) the Tahoe ControlCenter, x86_64 slice, with the five imports 27.3's ControlCenter.framework
                 and ChronoUIServices dropped remapped to ones it still has (tools/m27/fixes/fix273cc-remap.py).
                 Weak NULL binds made it crash on launch, so no status items (clock, Control Center) were placed.
Needs lipo, codesign and clang (Xcode command line tools; on Linux portable/bin and any clang).
"""
import os, plistlib, re, struct, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
FIXES = os.path.normpath(os.path.join(HERE, '..', '..', 'fixes'))
WS_REL = 'System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/WindowServer'
HOST_WS = os.path.join(os.environ.get('SRC_ROOT') or '/', WS_REL)


def run(*a, **k):
    return subprocess.run(list(a), check=True, **k)


def section(d, segname, sectname):
    ncmds = struct.unpack_from('<I', d, 16)[0]
    p = 32
    for _ in range(ncmds):
        cmd, size = struct.unpack_from('<II', d, p)
        if cmd == 0x19:
            nsects = struct.unpack_from('<I', d, p + 64)[0]
            s = p + 72
            for _ in range(nsects):
                sect = d[s:s + 16].rstrip(b'\0').decode()
                seg = d[s + 16:s + 32].rstrip(b'\0').decode()
                if seg == segname and sect == sectname:
                    _addr, sz, off = struct.unpack_from('<QQI', d, s + 32)
                    return off, sz
                s += 80
        p += size
    raise SystemExit(f'no {segname},{sectname}')


def squeeze(xml):
    """Minify a plist's XML the way fix21 did: drop the whitespace between tags."""
    return re.sub(rb'>\s+<', b'><', xml.strip())


def windowserver(tahoe, out):
    o = os.path.join(out, 'WindowServer')
    run('lipo', '-thin', 'x86_64', os.path.join(tahoe, WS_REL), '-output', o)
    d = bytearray(open(o, 'rb').read())
    off, sz = section(d, '__TEXT', '__info_plist')
    old = bytes(d[off:off + sz])
    end = old.index(b'</plist>') + len(b'</plist>')
    services_old = b'<key>Services</key><dict>'
    add = (b'<key>BKTouchStream</key><dict/><key>BKTouchDeliveryObservation</key><dict/>'
           b'<key>BKTouchEvents</key><dict/>')
    new = squeeze(old[:end])
    assert services_old in new and b'BKTouchStream' not in new, 'unexpected WindowServer __info_plist'
    new = new.replace(services_old, services_old + add, 1)
    plistlib.loads(new)  # still a valid plist
    assert len(new) <= sz, f'patched plist {len(new)} > section {sz}'
    d[off:off + sz] = new + b'\n' * (sz - len(new))
    open(o, 'wb').write(d)
    ents = os.path.join(out, 'WindowServer.ents')
    open(ents, 'wb').write(run('codesign', '-d', '--entitlements', '-', '--xml', HOST_WS, capture_output=True).stdout)
    run('codesign', '-f', '-s', '-', '-i', 'com.apple.WindowServer', '--entitlements', ents, o)
    os.chmod(o, 0o755)


def logind(tahoe, out):
    o = os.path.join(out, 'logind')
    run('lipo', '-thin', 'x86_64', os.path.join(tahoe, 'System/Library/CoreServices/logind'), '-output', o)
    run('codesign', '-f', '-s', '-', '-i', 'com.apple.logind', '--entitlements', os.path.join(FIXES, 'fix74-logind.ent'), o)
    os.chmod(o, 0o755)


def diskarbitrationd(tahoe, out):
    o = os.path.join(out, 'diskarbitrationd')
    run(sys.executable, os.path.join(FIXES, 'fix88-patch-da.py'), os.path.join(tahoe, 'usr/libexec/diskarbitrationd'), o)
    for junk in (o + '.ents.plist', o + '.o'):
        if os.path.exists(junk):
            os.remove(junk)
    os.chmod(o, 0o755)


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


# fix273ns: the Tahoe nsurlsessiond sends 5 NSURLSessionConfiguration selectors 27.3 removed
# (set_watchExtensionBundleIdentifier: is hit at launch: unrecognized selector -> crash loop, both the user agent and
# nsurlsessiond_privileged). Each send becomes "message to nil".
NS_GONE = ['set_watchExtensionBundleIdentifier:', 'backgroundSchedulingPriority', 'setAutomaticRetry:',
           'setBackgroundSchedulingDelay:', 'setBackgroundSchedulingPriority:']


def nsurlsessiond(tahoe, out):
    thin_patch_sign(os.path.join(tahoe, 'usr/libexec/nsurlsessiond'), os.path.join(out, 'nsurlsessiond'),
                    [os.path.join(FIXES, 'fix273sel.py'), 'nil', 'THIN', 'OUT', *NS_GONE])


# fix273pc: parsecd (overlay batch) calls DeviceContextUtil.deviceCountryCode(), gone in 27.3 (weak NULL -> rip 0).
# 27.3 has the static getter DeviceContextUtil.countryCode with the same ABI (returns String?). Two PegasusKit
# non-allocating inits (cfc) have no 27.3 export either; they only get the weak bit so the launch still binds.
PC_MAP = ['_$s20PegasusConfiguration17DeviceContextUtilV17deviceCountryCodeSSSgyFZ='
          '_$s20PegasusConfiguration17DeviceContextUtilV11countryCodeSSSgvgZ',
          'weak:_$s20PegasusConfiguration0B7ManagerC8defaults7context13configFactory13urlDataSource17authTokenProvider8delegateACSo14NSUserDefaultsCSg_AA15ContextProtocol_pSgAA06ConfigG0_pSgAA07URLDataJ11Convertible_pSgAA011NetworkAuthL9Providing_pSgAA0aS8Delegate_pSgtcfc',
          'weak:_$s20PegasusConfiguration10ParsecKeysCACycfc']


def parsecd(tahoe, out):
    tb = os.path.join(os.path.dirname(os.path.abspath(tahoe)), 'tahoe_x86b')
    thin_patch_sign(os.path.join(tb, 'System/Library/PrivateFrameworks/CoreParsec.framework/parsecd'),
                    os.path.join(out, 'parsecd'), [os.path.join(FIXES, 'fix273remap.py'), 'THIN', 'OUT', *PC_MAP])


# fix273rp: the Tahoe rapportd answers companionLinkActivateClient:completion: with (devices, error), 27.3's reply
# block takes (devices, nil-or-string, error): the reply proxy read a third argument nobody passed and rapportd died on
# its first client. Three call sites become (devices, nil, error) through a code cave; site bytes are checked first.
def rapportd(tahoe, out):
    thin_patch_sign(os.path.join(tahoe, 'usr/libexec/rapportd'), os.path.join(out, 'rapportd'),
                    [os.path.join(FIXES, 'fix273rp.py'), 'THIN', 'OUT'])


def main():
    tahoe, out = sys.argv[1], sys.argv[2]
    os.makedirs(out, exist_ok=True)
    windowserver(tahoe, out)
    logind(tahoe, out)
    diskarbitrationd(tahoe, out)
    controlcenter(tahoe, out)
    nsurlsessiond(tahoe, out)
    parsecd(tahoe, out)
    rapportd(tahoe, out)
    print('stand-in fixes written to', out)


if __name__ == '__main__':
    main()
