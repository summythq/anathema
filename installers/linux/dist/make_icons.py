#!/usr/bin/env python3
"""Renders the app icon (the mark on paper) from apps/shared/art/mark.json at 16 to 512 px.

Each cell is a whole number of device pixels, `size // 13`, and the remainder is padding (DESIGN.md 4). Standard library
only. Run:  python3 installers/linux/dist/make_icons.py
"""
import json
import struct
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
ART = json.loads((HERE.parents[2] / "apps/shared/art/mark.json").read_text())
PAPER = (255, 255, 255)


def png(path, w, h, rows):
    raw = b"".join(b"\x00" + bytes(c for px in row for c in px) for row in rows)

    def chunk(t, d):
        c = struct.pack(">I", len(d)) + t + d
        return c + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)

    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def hexrgb(s):
    return tuple(int(s[i:i + 2], 16) for i in (1, 3, 5))


def render(size):
    n = ART["width"]
    cell = max(1, size // n)
    pad = (size - cell * n) // 2
    pal = {k: hexrgb(v) for k, v in ART["palette"].items()}
    rows = []
    for y in range(size):
        row = []
        for x in range(size):
            cx, cy = (x - pad) // cell, (y - pad) // cell
            ch = ART["rows"][cy][cx] if 0 <= cx < n and 0 <= cy < n and x >= pad and y >= pad else "."
            row.append(PAPER if ch == "." else pal[ch])
        rows.append(row)
    return rows


for s in (16, 32, 64, 128, 256, 512):
    png(HERE / "icons" / f"{s}x{s}" / "apps" / "net.summyt.anathema.installer.png", s, s, render(s))
