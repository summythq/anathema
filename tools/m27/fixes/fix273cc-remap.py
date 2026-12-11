#!/usr/bin/env python3
"""Rewrite the chained-fixups imports of the Tahoe ControlCenter stand-in that 27.3's ControlCenter.framework /
ChronoUIServices no longer export, so the weak (NULL) bind never gets called.
usage: ccremap.py IN_THIN_X86_64_MACHO OUT   (works on the Tahoe binary and on the pipeline's weakened copy)
For each map entry: if the replacement symbol is already imported, copy that import entry (lib ordinal + name);
else overwrite the old name in the symbol pool with the (shorter) replacement name. The weak bit is kept set."""
import struct, sys
MAP = {
 '_$s13ControlCenter0aB29CopyCompactClockDateFormatterSo06NSDateG0CyF':
   '_$s13ControlCenter0aB26CopyClockDateOnlyFormatterSo06NSDateG0CyF',
 '_$s13ControlCenter0aB27ModulePreferencesControllerC013defaultShowInaB0AC13ConfigurationOvg':
   '_$s13ControlCenter0aB27ModulePreferencesControllerC20defaultShowInMenuBarAC13ConfigurationOvg',
 '_$s16ChronoUIServices25ControlIconViewParametersV11defaultTint7SwiftUI5ColorVvs': '_swift_release',
 '_$s16ChronoUIServices25ControlIconViewParametersV17primaryShapeStyle7SwiftUI03AnyhI0Vvs': '_swift_release',
 '_$s13ControlCenter16ClockPreferencesC7combine10dateString04timeG09withMonthS2S_SSSbSgtFZ':
   '_$s13ControlCenter16ClockPreferencesC7combine10dateString04timeG0S2S_SStFZ',
}
d = bytearray(open(sys.argv[1], 'rb').read())
magic, _, _, _, ncmds = struct.unpack_from('<IiiII', d, 0)
assert magic == 0xfeedfacf
off = 32; cf = None
for _ in range(ncmds):
    cmd, sz = struct.unpack_from('<II', d, off)
    if cmd == 0x80000034: cf = struct.unpack_from('<IIII', d, off)
    off += sz
_, _, dataoff, datasize = cf
_, _, imp_off, sym_off, count, fmt, _ = struct.unpack_from('<IIIIIII', d, dataoff)
assert fmt == 1  # DYLD_CHAINED_IMPORT, 4 bytes: lib:8 weak:1 name:23
ents = {}
for i in range(count):
    v = struct.unpack_from('<I', d, dataoff + imp_off + 4 * i)[0]
    p = dataoff + sym_off + (v >> 9)
    ents[d[p:d.index(b'\0', p)].decode()] = (i, v, p)
for old, new in MAP.items():
    if old not in ents: print('skip (already done / absent):', old[:60]); continue
    i, v, p = ents[old]
    if new in ents:
        nv = ents[new][1] | 0x100
        struct.pack_into('<I', d, dataoff + imp_off + 4 * i, nv)
        print('import %d -> copy of entry %d (%s)' % (i, ents[new][0], new[:60]))
    else:
        assert len(new) < len(old), 'replacement longer than the pool string'
        d[p:p + len(old) + 1] = new.encode() + b'\0' * (len(old) - len(new) + 1)
        print('import %d name rewritten in place (%s)' % (i, new[:60]))
open(sys.argv[2], 'wb').write(d)
