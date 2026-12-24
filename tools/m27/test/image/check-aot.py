#!/usr/bin/env python3
"""Checks translated programs after a power cut: check-aot.py AOT_DIR [--newer EPOCH] [--delete]
Each .x86 must be a thin x86_64 Mach-O whose size fits its load commands and whose signature's page hashes match."""
import hashlib, os, struct, sys
from pathlib import Path

def why(d):
    if len(d) < 32 or d[:4] != b"\xcf\xfa\xed\xfe": return "no Mach-O header"
    cpu, ncmds = struct.unpack_from("<I", d, 4)[0], struct.unpack_from("<I", d, 16)[0]
    if cpu != 0x01000007: return "not x86_64"
    o, end, sig = 32, 0, None
    for _ in range(ncmds):
        if o + 8 > len(d): return "load commands cut short"
        cmd, size = struct.unpack_from("<II", d, o)
        if size < 8 or o + size > len(d): return "bad load command"
        if cmd == 0x19: off, n = struct.unpack_from("<QQ", d, o + 40); end = max(end, off + n)
        if cmd == 0x1d: sig = struct.unpack_from("<II", d, o + 8); end = max(end, sum(sig))
        o += size
    if end != len(d): return f"size {len(d)}, load commands say {end}"
    if not sig: return "no signature"
    off, n = sig
    magic, _, count = struct.unpack_from(">III", d, off)
    if magic != 0xfade0cc0: return "bad signature"
    cds = 0
    for i in range(count):
        _, at = struct.unpack_from(">II", d, off + 12 + 8 * i)
        c = off + at
        if struct.unpack_from(">I", d, c)[0] != 0xfade0c02: continue
        hoff, _, _, slots, limit = struct.unpack_from(">IIIII", d, c + 16)
        hsize, htype, _, shift = struct.unpack_from(">BBBB", d, c + 36)
        h = {1: hashlib.sha1, 2: hashlib.sha256, 3: hashlib.sha256, 4: hashlib.sha384}[htype]
        page = 1 << shift if shift else limit
        for k in range(slots):
            if h(d[k * page:min((k + 1) * page, limit)]).digest()[:hsize] != d[c + hoff + k * hsize:c + hoff + (k + 1) * hsize]:
                return f"page {k} does not match its signature"
        cds += 1
    return None if cds else "signature without a code directory"

aot = Path(sys.argv[1])
newer = float(sys.argv[sys.argv.index("--newer") + 1]) if "--newer" in sys.argv else None
files = sorted(aot.glob("*.x86"))
bad = []
for f in files:
    r = why(f.read_bytes())
    if r is None and newer and f.stat().st_mtime > newer: r = "written after the cut-off"
    if r: bad.append(f); print(f.name, r)
print(len(files), "checked,", len(bad), "bad or late")
if "--delete" in sys.argv:
    for f in bad: f.unlink()
