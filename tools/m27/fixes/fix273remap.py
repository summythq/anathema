#!/usr/bin/env python3
"""fix273remap.py IN_THIN_X86_64_MACHO OUT (OLD=NEW | weak:SYMBOL) ...
Same technique as tools/m27/fixes/fix273cc-remap.py, with the map on the command line: re-point a chained-fixups import that
27.3 no longer exports at a symbol that it does export (a weak bind to a missing symbol is NULL and the first call crashes).
If NEW is already imported, copy that import entry (library ordinal + name) with the weak bit set; else overwrite OLD in the
symbol pool with NEW (NEW must not be longer than OLD). weak:SYMBOL only sets the weak bit of that import (what
build_signed.py does for every import the 27.3 caches no longer export, so a missing symbol no longer fails the launch).
Re-sign afterwards."""
import struct, sys
d = bytearray(open(sys.argv[1], 'rb').read())
pairs = [a.split('=', 1) if not a.startswith('weak:') else (a, None) for a in sys.argv[3:]]
magic, _, _, _, ncmds = struct.unpack_from('<IiiII', d, 0)
assert magic == 0xfeedfacf
off = 32; cf = None
for _ in range(ncmds):
    cmd, sz = struct.unpack_from('<II', d, off)
    if cmd == 0x80000034: cf = struct.unpack_from('<IIII', d, off)
    off += sz
_, _, dataoff, datasize = cf
_, _, imp_off, sym_off, count, fmt, _ = struct.unpack_from('<IIIIIII', d, dataoff)
assert fmt == 1
ents = {}
for i in range(count):
    v = struct.unpack_from('<I', d, dataoff + imp_off + 4 * i)[0]
    p = dataoff + sym_off + (v >> 9)
    ents[d[p:d.index(b'\0', p)].decode()] = (i, v, p)
for old, new in pairs:
    if new is None:
        sym = old[5:]
        if sym not in ents: print('skip (absent):', sym[:60]); continue
        i, v, p = ents[sym]
        struct.pack_into('<I', d, dataoff + imp_off + 4 * i, v | 0x100)
        print('import %d weak bit set (%s)' % (i, sym[:60])); continue
    if old not in ents: print('skip (already done / absent):', old[:60]); continue
    i, v, p = ents[old]
    if new in ents:
        struct.pack_into('<I', d, dataoff + imp_off + 4 * i, ents[new][1] | 0x100)
        print('import %d -> copy of entry %d (%s)' % (i, ents[new][0], new[:60]))
    else:
        assert len(new) <= len(old), 'replacement longer than the pool string'
        d[p:p + len(old) + 1] = new.encode() + b'\0' * (len(old) - len(new) + 1)
        print('import %d name rewritten in place (%s)' % (i, new[:60]))
open(sys.argv[2], 'wb').write(d)
