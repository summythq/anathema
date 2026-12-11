#!/usr/bin/env python3
"""Write the decompressed system payload of a macOS full-installer asset zip to stdout (an Apple Archive stream).

usage: pbzx_stream.py UPDATE.zip | aa extract -d DIR ...

The zip (inside SharedSupport.dmg, com_apple_MobileAsset_MacSoftwareUpdate/<hash>.zip) holds the system volume as
AssetData/payloadv2/payload.000 ... payload.NNN, each a pbzx stream (xz chunks, or raw chunks when incompressible).
"""
import lzma, struct, sys, zipfile


def main():
    z = zipfile.ZipFile(sys.argv[1])
    names = sorted(n for n in z.namelist() if n.startswith('AssetData/payloadv2/payload.') and n[-3:].isdigit())
    if not names:
        sys.exit('no AssetData/payloadv2/payload.NNN in ' + sys.argv[1])
    out = sys.stdout.buffer
    for i, n in enumerate(names):
        with z.open(n) as f:
            head = f.read(12)
            if head[:4] != b'pbzx':
                sys.exit(f'{n}: not pbzx')
            while True:
                h = f.read(16)
                if len(h) < 16:
                    break
                _flags, size = struct.unpack('>QQ', h)
                c = f.read(size)
                out.write(lzma.decompress(c) if c[:6] == b'\xfd7zXZ\x00' else c)
        print(f'payload {i + 1}/{len(names)}', file=sys.stderr, flush=True)


if __name__ == '__main__':
    main()
