#!/usr/bin/env python3
"""Builds the Anathema installer artwork from its definitions.

Writes, next to this file:
  mark.json, welcome.json     the pixel grids every installer draws from
  png/<name>@1x|2x|3x.png     reference renders (nearest neighbour, whole-pixel scale)

Standard library only. Run:  python3 apps/shared/art/make_art.py

The welcome picture is defined by the drawing operations of the reference Windows app (Welcome.cs, Desk.Computer),
replayed in order onto a 64 x 56 grid. The logomark is the same 13 x 13 grid the Windows app computes.
"""
import json
import struct
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent

PALETTE = {
    "K": "#111111",  # ink
    "W": "#FFFFFF",  # paper
    "L": "#BDBDBF",  # line
    "R": "#D7191F",  # red (the blade)
    "D": "#9A1012",  # dark red (shaded edge of the USB drive)
}


def mark_grid():
    """13 x 13 circle with a three pixel red slash. Mirrors Desk.Mark in the Windows app."""
    rows = []
    for y in range(13):
        row = ""
        for x in range(13):
            dx, dy = abs(6 - x), abs(6 - y)
            outer = dx <= 5 and dy <= 5 and (dy <= 2 or dx <= 4) and (dx <= 2 or dy <= 4)
            inner = dx <= 3 and dy <= 3 and (dy <= 2 or dx <= 2)
            slash = 11 <= x + y <= 13
            if slash:
                row += "R"
            elif outer and not inner:
                row += "K"
            else:
                row += "."
        rows.append(row)
    return rows


def welcome_grid(mark):
    """64 x 56 desktop computer with a red USB drive in front. Mirrors Desk.Computer in the Windows app."""
    w, h = 64, 56
    g = [["."] * w for _ in range(h)]

    def r(x, y, rw, rh, c="K"):
        for yy in range(y, y + rh):
            for xx in range(x, x + rw):
                if 0 <= xx < w and 0 <= yy < h:
                    g[yy][xx] = c

    r(6, 51, 56, 1); r(9, 52, 47, 1, "L")
    r(4, 38, 53, 12); r(5, 39, 50, 9, "W"); r(55, 39, 1, 10, "L")
    r(6, 49, 7, 2); r(46, 49, 7, 2)
    r(7, 41, 8, 4); r(8, 42, 6, 2, "W"); r(8, 43, 2, 1)
    for i in range(5):
        r(18 + i * 2, 42, 1, 4)
    r(32, 41, 19, 2); r(48, 45, 3, 1, "R")
    r(19, 34, 21, 4); r(20, 34, 18, 3, "W"); r(35, 34, 3, 3, "L")
    r(14, 36, 31, 3); r(15, 37, 28, 1, "W")
    r(9, 4, 41, 30); r(10, 3, 39, 32); r(11, 2, 37, 34)
    r(10, 5, 38, 27, "W"); r(11, 4, 36, 29, "W"); r(12, 3, 34, 31, "W")
    r(47, 5, 1, 27, "L"); r(11, 33, 35, 1, "L")
    r(13, 6, 31, 23); r(12, 7, 33, 21); r(14, 5, 29, 25)
    r(14, 7, 29, 21, "W"); r(15, 6, 27, 23, "W")
    r(15, 7, 27, 1, "L"); r(14, 8, 1, 19, "L")
    r(40, 31, 3, 1); r(13, 31, 5, 1)
    # the logomark on the screen, drawn at 1:1 with its top left at (22, 11); transparent cells show the screen
    for my, line in enumerate(mark):
        for mx, c in enumerate(line):
            if c != ".":
                g[11 + my][22 + mx] = c
    # the USB drive sits in front of the case
    r(34, 46, 27, 9); r(35, 47, 7, 7, "W"); r(37, 48, 2, 2); r(37, 51, 2, 2)
    r(42, 45, 18, 10); r(43, 46, 16, 8, "R"); r(58, 46, 1, 8, "D")
    r(54, 49, 3, 2, "W")
    return ["".join(row) for row in g]


def png(rows, palette, scale):
    h, w = len(rows), len(rows[0])
    colours = {k: tuple(int(v[i:i + 2], 16) for i in (1, 3, 5)) + (255,) for k, v in palette.items()}
    colours["."] = (0, 0, 0, 0)
    raw = bytearray()
    for line in rows:
        px = b"".join(bytes(colours[c]) * scale for c in line)
        for _ in range(scale):
            raw += b"\x00" + px
    def chunk(tag, data):
        body = tag + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)
    head = struct.pack(">IIBBBBB", w * scale, h * scale, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(bytes(raw), 9)) + chunk(b"IEND", b"")


def main():
    mark = mark_grid()
    welcome = welcome_grid(mark)
    art = {
        "mark": {
            "width": 13, "height": 13, "rows": mark,
            "displaySizes": {"sidebar": 26, "welcome": 13},
            "note": "Draw each cell as a whole number of device pixels. Sidebar: 2 points per cell.",
        },
        "welcome": {
            "width": 64, "height": 56, "rows": welcome,
            "displaySize": {"width": 128, "height": 112},
            "note": "Draw at 2 points per cell. Where 2 x the display scale is not a whole number, round the cell size to whole device pixels (nearest neighbour, never smoothed).",
        },
    }
    for name, a in art.items():
        doc = {"name": name, "palette": PALETTE, "transparent": ".", **a}
        (HERE / f"{name}.json").write_text(json.dumps(doc, indent=2) + "\n")
    out = HERE / "png"
    out.mkdir(exist_ok=True)
    # 1x/2x/3x are display scales. Cell size at 1x is 2 points for both pictures, so 2, 4 and 6 pixels per cell.
    for name, a in art.items():
        for n in (1, 2, 3):
            (out / f"{name}@{n}x.png").write_bytes(png(a["rows"], PALETTE, 2 * n))
    # the mark also appears small (13 points, one point per cell) inside the welcome picture
    for n in (1, 2, 3):
        (out / f"mark-small@{n}x.png").write_bytes(png(mark, PALETTE, n))


if __name__ == "__main__":
    main()
