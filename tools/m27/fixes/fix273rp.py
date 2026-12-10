#!/usr/bin/env python3
"""fix273rp.py IN_THIN_X86_64_MACHO OUT : make the Tahoe rapportd's companionLinkActivateClient:completion: answer in
27.3's reply format. Re-sign afterwards.

Why: RPCompanionLinkXPCServerInterface is defined by both rapportd and 27.3's Rapport.framework; the runtime keeps the
framework's copy. In 27.3 the reply block of -companionLinkActivateClient:completion: is
    @?<v@?@"NSArray"@"NSString"@"NSError">     (Tahoe: @?<v@?@"NSArray"@"NSError">)
rapportd still calls it as block(devices, error). Foundation's reply proxy then reads a third argument that nobody passed
(garbage in rcx), -[NSXPCConnection _decodeAndInvokeMessageWithEvent:reply:flags:] runs objc_opt_isKindOfClass on it and
rapportd dies with SIGSEGV on the first client connection (crash loop). The three call sites become block(devices, nil, error).
Each site is rewritten as a jmp to a few instructions in the zero slack at the end of __TEXT (3.4 KB, r-x, no section).
Every site is checked byte for byte before it is touched, so a different rapportd build fails instead of being corrupted.
The one import 27.3 does not export (LSKDomain.applicationServiceDiscovery) gets its weak bit (fix273remap.py)."""
import os, struct, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import fix273sel as F

inp, outp = sys.argv[1:3]
d = bytearray(open(inp, 'rb').read())
segs, secs, cf = F.parse(d)
text = [s for s in segs if s[0] == '__TEXT'][0]
_n, tvm, tvs, tfo, tfs = text
assert tfo == 0 and tvm + tfs == tvm + tvs
last = max(a + sz for (sg, sn), (a, sz, o) in secs.items() if sg == '__TEXT')
cave = (last + 15) & ~15
end = tvm + tfs
CAVE_FREE = end - cave
assert CAVE_FREE >= 128 and not any(d[cave - tvm:end - tvm]), 'no free zero slack at the end of __TEXT'

def off(va): return va - tvm

# (address, expected old bytes, replacement code placed in the cave, resume address)
sites = [
    # A: companionLinkActivateClient:completion: body, block(devices, error): rdx=error -> rcx=error, rdx=nil
    (0x10004939b, bytes.fromhex('488b5028' '488bbd88feffff'),
     bytes.fromhex('488b4828' '31d2' '488bbd88feffff'), 0x1000493a6),
    # B: block invoke 0x100049e72, block(nil, error)
    (0x100049ec4, bytes.fromhex('488b5028' '488b4710' '31f6'),
     bytes.fromhex('488b4828' '488b4710' '31f6' '31d2'), 0x100049ece),
    # C: block invoke 0x100049f76, block(NSArray0 or nil, error)
    (0x10004a0af, bytes.fromhex('4c89f2' 'ff5710'),
     bytes.fromhex('4c89f1' '31d2' 'ff5710'), 0x10004a0b5),
]
p = cave
for va, old, new, back in sites:
    assert bytes(d[off(va):off(va) + len(old)]) == old, 'unexpected bytes at %#x: %s' % (va, d[off(va):off(va) + len(old)].hex())
    code = new + b'\xe9' + struct.pack('<i', back - (p + len(new) + 5))
    assert p + len(code) <= end
    d[off(p):off(p) + len(code)] = code
    d[off(va):off(va) + len(old)] = b'\xe9' + struct.pack('<i', p - (va + 5)) + b'\x90' * (len(old) - 5)
    print('site %#x -> cave %#x (%d bytes)' % (va, p, len(code)))
    p = (p + len(code) + 15) & ~15
open(outp, 'wb').write(d)
subprocess.run([sys.executable, os.path.join(HERE, 'fix273remap.py'), outp, outp,
                'weak:_$s14LocalStatusKit9LSKDomainO27applicationServiceDiscoveryyA2CmFWC'], check=True)
