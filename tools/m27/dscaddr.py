#!/usr/bin/env python3
"""Map x86_64 dyld shared cache vmaddrs to (subcache file, file offset) using each file's mapping table.
usage: dscaddr.py CACHEDIR VMADDR[:NBYTES] ...   (prints file, offset and the bytes there)"""
import glob, os, struct, sys


def maps(d):
    out = []
    for f in sorted(glob.glob(os.path.join(d, 'dyld_shared_cache_x86_64*'))):
        if f.endswith(('.map', '.atlas')):
            continue
        h = open(f, 'rb').read(0x200)
        if not h.startswith(b'dyld_v1'):
            continue
        moff, mcnt = struct.unpack('<II', h[0x10:0x18])
        h = open(f, 'rb').read(moff + 32 * mcnt)
        for i in range(mcnt):
            a, s, fo, _mx, _ip = struct.unpack('<QQQII', h[moff + 32 * i:moff + 32 * i + 32])
            out.append((a, s, fo, f))
    return out


def main(d, args):
    m = maps(d)
    for x in args:
        va, n = (x.split(':') + ['8'])[:2]
        va, n = int(va, 16), int(n)
        for a, s, fo, f in m:
            if a <= va < a + s:
                off = fo + va - a
                b = open(f, 'rb'); b.seek(off)
                print(f'{va:#x} {os.path.basename(f)} {off} {b.read(n).hex()}')
                break
        else:
            print(f'{va:#x} not mapped')


if __name__ == '__main__':
    main(sys.argv[1], sys.argv[2:])
