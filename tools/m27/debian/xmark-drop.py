#!/usr/bin/env python3
"""Drop entries from an anathema-xboot early-marker blob (xmark.bin) by site address.

usage: xmark-drop.py IN OUT SITE [SITE ...]      (sites in hex, e.g. 102550)

xmark.bin: "MARK" magic, u32 count, then per entry: u64 site, u8 site_len, 8 expected bytes, u64 cave, u16 cave_len,
cave bytes. xboot patches each site with `jmp rel32` to its cave.

The entry at site 0x102550 hooks the #GP trampoline in __HIB. Trampolines execute from the dblmap alias, so the
rel32 there lands at dblmap+0xa2dc00 (unmapped): every user #GP then page-faults on IST with user GS and the
machine hangs (boot175-184). Drop 102550 for any build whose kernel uses the dblmap.
"""
import struct, sys

src, dst, drop = sys.argv[1], sys.argv[2], {int(a, 16) for a in sys.argv[3:]}
b = open(src, "rb").read()
assert b[:4] == b"MARK"
n = struct.unpack_from("<I", b, 4)[0]
o, keep = 8, []
for _ in range(n):
    clen = struct.unpack_from("<H", b, o + 25)[0]
    e = b[o:o + 27 + clen]
    o += 27 + clen
    site = struct.unpack_from("<Q", e, 0)[0]
    if site in drop:
        print("dropped site %#x" % site)
    else:
        keep.append(e)
assert o == len(b)
open(dst, "wb").write(b[:4] + struct.pack("<I", len(keep)) + b"".join(keep))
print("%d -> %d entries" % (n, len(keep)))
