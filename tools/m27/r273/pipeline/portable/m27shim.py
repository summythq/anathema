#!/usr/bin/env python3
"""codesign / lipo stand-ins for a Linux build host (pipeline/portable/bin). Covers exactly the forms the m27
pipeline uses; anything else fails loudly. Signing and entitlement reads go through m27aot's built-in signer
($M27AOT, default `m27aot` on PATH), which produces the same bytes as `codesign -s -`.

  codesign -d -v FILE                              -> "Identifier=ID" on stderr
  codesign -d --entitlements - [--xml] FILE        -> XML entitlements on stdout
  codesign -f -s - -i ID [--entitlements F] FILE   -> ad-hoc sign in place
  lipo -archs FILE                                 -> arch names
  lipo -thin ARCH IN -output OUT                   -> extract one slice of a fat file (or copy a thin one)
"""
import os, struct, subprocess, sys

AOT = os.environ.get('M27AOT', 'm27aot')


def arch_name(ct, cs):
    ct &= 0xffffffff
    cs &= 0xffffffff
    if ct == 0x01000007:
        return {3: 'x86_64', 8: 'x86_64h'}.get(cs & 0xff, f'x86_64(sub {cs:#x})')
    if ct == 0x0100000c:  # arm64e: subtype 2, or the pointer-auth ABI bit (versioned arm64e)
        return 'arm64e' if (cs & 0xff) == 2 or cs & 0x80000000 else 'arm64'
    return f'cpu{ct:#x}'


def die(msg):
    sys.stderr.write(f'{os.path.basename(sys.argv[0])} (m27 shim): {msg}\n')
    sys.exit(1)


def aot(*a, capture=True):
    r = subprocess.run([AOT, *a], capture_output=capture)
    if r.returncode != 0:
        die(f'm27aot {" ".join(a)} failed: {r.stderr.decode(errors="replace").strip()[:200]}')
    return r.stdout


def slices(data):
    """[(arch, offset, size)] of a Mach-O (fat or thin)."""
    magic = struct.unpack('>I', data[:4])[0]
    if magic in (0xcafebabe, 0xcafebabf):
        n = struct.unpack('>I', data[4:8])[0]
        out, wide = [], magic == 0xcafebabf
        for i in range(n):
            if wide:
                ct, cs, off, size = struct.unpack('>iiQQ', data[8 + i * 32:8 + i * 32 + 24])
            else:
                ct, cs, off, size = struct.unpack('>iiII', data[8 + i * 20:8 + i * 20 + 16])
            out.append((arch_name(ct, cs), off, size))
        return out
    m = struct.unpack('<I', data[:4])[0]
    if m == 0xfeedfacf:
        ct, cs = struct.unpack('<iI', data[4:12])
        return [(arch_name(ct, cs), 0, len(data))]
    die('not a Mach-O file')


def sig_blob(data, want_type, want_magic):
    """Return the blob of the given type from the first signed slice, b'' if that slice has none,
    None if no slice is signed. Works for any arch."""
    for _, off, size in slices(data):
        m = data[off:off + size]
        ncmds = struct.unpack('<I', m[16:20])[0]
        p = 32
        for _ in range(ncmds):
            cmd, sz = struct.unpack('<II', m[p:p + 8])
            if cmd == 0x1d:  # LC_CODE_SIGNATURE
                do, ds = struct.unpack('<II', m[p + 8:p + 16])
                sb = m[do:do + ds]
                for i in range(struct.unpack('>I', sb[8:12])[0]):
                    typ, bo = struct.unpack('>II', sb[12 + 8 * i:20 + 8 * i])
                    if typ == want_type and sb[bo:bo + 4] == want_magic:
                        return sb[bo:bo + struct.unpack('>I', sb[bo + 4:bo + 8])[0]]
                return b''
            p += sz
    return None


def macho_ident(data):
    cd = sig_blob(data, 0, b'\xfa\xde\x0c\x02')
    if not cd:
        die('code object is not signed at all')
    io = struct.unpack('>I', cd[20:24])[0]
    return cd[io:cd.index(b'\0', io)].decode()


def cf_xml(v):
    # CFPropertyList compact XML, as codesign -d --entitlements - --xml prints it
    from xml.sax.saxutils import escape as esc
    escape = lambda t: esc(t, {'"': '&quot;'})
    if isinstance(v, bool):
        return '<true/>' if v else '<false/>'
    if isinstance(v, int):
        return f'<integer>{v}</integer>'
    if isinstance(v, str):
        return f'<string>{escape(v)}</string>'
    if isinstance(v, bytes):
        import base64
        return f'<data>{base64.b64encode(v).decode()}</data>'
    if isinstance(v, list):
        return '<array>' + ''.join(cf_xml(x) for x in v) + '</array>'
    if isinstance(v, dict):
        return '<dict>' + ''.join(f'<key>{escape(k)}</key>{cf_xml(v[k])}' for k in sorted(v)) + '</dict>'
    die(f'entitlements: unsupported plist type {type(v).__name__}')


def codesign(a):
    if a[:2] == ['-d', '-v'] and len(a) == 3:
        sys.stderr.write(f'Executable={a[2]}\nIdentifier={macho_ident(open(a[2], 'rb').read())}\n')
        return
    if a[:3] == ['-d', '--entitlements', '-']:
        rest = [x for x in a[3:] if x != '--xml']
        if len(rest) != 1:
            die(f'unsupported: codesign {" ".join(a)}')
        b = sig_blob(open(rest[0], 'rb').read(), 5, b'\xfa\xde\x71\x71')
        if b is None:
            die('code object is not signed at all')
        if b:  # nothing when signed without entitlements, like codesign
            import plistlib
            sys.stdout.write('<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" '
                             '"https://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0">'
                             + cf_xml(plistlib.loads(b[8:])) + '</plist>\n')
        return
    if a[:3] == ['-f', '-s', '-']:
        rest, ident, ents = a[3:], None, None
        while len(rest) > 1:
            if rest[0] == '-i':
                ident, rest = rest[1], rest[2:]
            elif rest[0] == '--entitlements':
                ents, rest = rest[1], rest[2:]
            else:
                die(f'unsupported option {rest[0]}')
        if len(rest) != 1:
            die(f'unsupported: codesign {" ".join(a)}')
        cmd = ['--sign', rest[0]]
        if ident:
            cmd += ['--ident', ident]
        if ents:
            cmd += ['--entitlements', ents]
        aot(*cmd)
        return
    die(f'unsupported: codesign {" ".join(a)}')


def lipo(a):
    if len(a) == 2 and a[0] == '-archs':
        print(' '.join(s[0] for s in slices(open(a[1], 'rb').read())))
        return
    if len(a) == 5 and a[0] == '-thin' and a[3] == '-output':
        data = open(a[2], 'rb').read()
        for arch, off, size in slices(data):
            if arch == a[1]:
                open(a[4], 'wb').write(data[off:off + size])
                os.chmod(a[4], os.stat(a[2]).st_mode & 0o7777)
                return
        die(f'{a[2]} has no {a[1]} slice')
    die(f'unsupported: lipo {" ".join(a)}')


if __name__ == '__main__':
    tool = os.path.basename(sys.argv[0])
    {'codesign': codesign, 'lipo': lipo}.get(tool, lambda a: die('call me as codesign or lipo'))(sys.argv[1:])
