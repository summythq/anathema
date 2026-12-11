#!/usr/bin/env python3
"""Locate (or fetch) one member of a xar archive (InstallAssistant.pkg) without unpacking the rest.

usage: xar_member.py SRC NAME            print "offset size encoding" of NAME's data in SRC
       xar_member.py SRC NAME --out FILE  write NAME's (uncompressed, 'octet-stream') data to FILE

SRC is a local path or an https URL (then only the header/TOC and NAME's byte range are downloaded, with curl).
InstallAssistant.pkg stores SharedSupport.dmg uncompressed, so this gives the dmg directly.
"""
import struct, subprocess, sys, zlib
import xml.etree.ElementTree as ET


def read_range(src, off, n):
    if src.startswith(('http://', 'https://')):
        r = subprocess.run(['curl', '-sfL', '-r', f'{off}-{off + n - 1}', src], capture_output=True, check=True)
        return r.stdout
    with open(src, 'rb') as f:
        f.seek(off)
        return f.read(n)


def locate(src, name):
    h = read_range(src, 0, 28)
    magic, hsize, _ver, toc_c, _toc_u, _ck = struct.unpack('>IHHQQI', h)
    if magic != 0x78617221:
        sys.exit(f'{src}: not a xar archive')
    toc = ET.fromstring(zlib.decompress(read_range(src, hsize, toc_c)))
    heap = hsize + toc_c
    for f in toc.iter('file'):
        if f.findtext('name') == name and f.find('data') is not None:
            d = f.find('data')
            enc = d.find('encoding').get('style') if d.find('encoding') is not None else ''
            return heap + int(d.findtext('offset')), int(d.findtext('length')), enc
    sys.exit(f'{name} not found in {src}')


def main():
    src, name = sys.argv[1], sys.argv[2]
    off, size, enc = locate(src, name)
    if '--out' not in sys.argv:
        print(off, size, enc)
        return
    if 'octet-stream' not in enc:
        sys.exit(f'{name} is stored with {enc}; use xar -xf instead')
    out = sys.argv[sys.argv.index('--out') + 1]
    if src.startswith(('http://', 'https://')):
        # resume a partial download: fetch the rest of the range and append (curl can't combine -C with -r)
        import os
        for _ in range(50):
            have = os.path.getsize(out) if os.path.exists(out) else 0
            if have >= size:
                break
            with open(out, 'ab') as fo:
                subprocess.run(['curl', '-sfL', '--retry', '20', '--retry-all-errors', '-r', f'{off + have}-{off + size - 1}', src],
                               stdout=fo)
    else:
        with open(src, 'rb') as fi, open(out, 'wb') as fo:
            fi.seek(off)
            left = size
            while left:
                b = fi.read(min(left, 64 << 20))
                if not b:
                    sys.exit('short read')
                fo.write(b)
                left -= len(b)
    import os
    if os.path.getsize(out) != size:
        sys.exit(f'{out}: size {os.path.getsize(out)} != {size}')
    print(f'{name}: {size} bytes -> {out}')


if __name__ == '__main__':
    main()
