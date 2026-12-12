#!/usr/bin/env python3
"""Patch Tahoe's x86_64 diskarbitrationd to serve macOS 27 DiskArbitration clients (see fix88-demux27.S), then
re-sign it ad hoc with Apple's identifier and entitlements.  usage: fix88-patch-da.py <tahoe diskarbitrationd> <out>"""
import os, struct, subprocess, sys
here = os.path.dirname(os.path.abspath(__file__))
src, out = sys.argv[1], sys.argv[2]
subprocess.run(['lipo', '-thin', 'x86_64', src, '-output', out], check=True)
ents = out + '.ents.plist'
open(ents, 'wb').write(subprocess.run(['codesign', '-d', '--entitlements', '-', '--xml', out], capture_output=True, check=True).stdout)
# -arch is Apple clang only; elsewhere name the Mach-O target (only __text is used, the code is the same)
ARCH = ['-arch', 'x86_64'] if sys.platform == 'darwin' else ['-target', 'x86_64-apple-macos15']
subprocess.run(['clang', *ARCH, '-c', os.path.join(here, 'fix88-demux27.S'), '-o', out + '.o'], check=True)
o = open(out + '.o', 'rb').read()
p, code = 32, None
for _ in range(struct.unpack_from('<I', o, 16)[0]):
    cmd, size = struct.unpack_from('<II', o, p)
    if cmd == 0x19:
        s = p + 72
        assert o[s:s + 7] == b'__text\0'
        n, off, _align, _reloff, nreloc = struct.unpack_from('<QIIII', o, s + 40)
        assert nreloc == 0, 'the code must be position independent'
        code = o[off:off + n]
    p += size
d = bytearray(open(out, 'rb').read())
BASE, CAVE, END = 0x100000000, 0x100022dc0, 0x100023000
SITE, DEMUX = 0x100012a71, 0x10001e258          # the call of _dispatch_mach_mig_demux
c = CAVE - BASE
assert len(code) <= END - CAVE and not any(d[c:END - BASE]), 'padding is not free'
d[c:c + len(code)] = code
f = SITE - BASE
call = lambda to: b'\xe8' + struct.pack('<i', to - (SITE + 5))
assert d[f:f + 5] == call(DEMUX), 'unexpected code at %#x' % SITE
d[f:f + 5] = call(CAVE)
open(out, 'wb').write(d)
subprocess.run(['codesign', '-f', '-s', '-', '-i', 'com.apple.diskarbitrationd', '--entitlements', ents, out], check=True)
os.remove(out + '.o'); os.remove(ents)
print('patched', out, 'demux27', len(code), 'bytes at %#x' % CAVE)
