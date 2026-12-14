#!/usr/bin/env python3
"""Renders the app icon (the mark on paper) from apps/shared/art/mark.json into an .iconset folder.

Each size uses a whole number of device pixels per cell, with the remainder as padding (DESIGN.md section 4).
Standard library only. Usage: make-icon.py OUT.iconset
"""
import json
import struct
import sys
import zlib
from pathlib import Path

ART = Path(__file__).resolve().parent.parent.parent / "apps/shared/art/mark.json"
SIZES = {"icon_16x16": 16, "icon_16x16@2x": 32, "icon_32x32": 32, "icon_32x32@2x": 64, "icon_128x128": 128,
         "icon_128x128@2x": 256, "icon_256x256": 256, "icon_256x256@2x": 512, "icon_512x512": 512, "icon_512x512@2x": 1024}


def png(width, height, rgb_rows):
    raw = b"".join(b"\x00" + bytes(row) for row in rgb_rows)

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def render(art, size):
    w, h = art["width"], art["height"]
    pal = {k: tuple(int(v[i:i + 2], 16) for i in (1, 3, 5)) for k, v in art["palette"].items()}
    # Leave about a tenth of the icon as margin, then take the largest whole cell that fits.
    cell = max(1, int(size * 0.8) // w)
    ox, oy = (size - w * cell) // 2, (size - h * cell) // 2
    rows = []
    for y in range(size):
        row = bytearray()
        for x in range(size):
            gx, gy = (x - ox) // cell, (y - oy) // cell
            c = (255, 255, 255)
            if 0 <= x - ox and 0 <= y - oy and gx < w and gy < h:
                ch = art["rows"][gy][gx]
                if ch != art["transparent"]:
                    c = pal[ch]
            row += bytes(c)
        rows.append(row)
    return png(size, size, rows)


def main():
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    art = json.loads(ART.read_text())
    for name, size in SIZES.items():
        (out / f"{name}.png").write_bytes(render(art, size))


main()
