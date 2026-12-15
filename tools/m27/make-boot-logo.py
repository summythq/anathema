"""Render the Apple glyph from a local macOS Helvetica.ttc with Pillow."""
import argparse
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont


def render(path):
    font = ImageFont.truetype(str(path), 120, index=0)
    glyph = "\uf8ff"
    mask = font.getmask(glyph, mode="L")
    missing = font.getmask("\u0378", mode="L")
    if not mask.getbbox() or (mask.size == missing.size and bytes(mask) == bytes(missing)):
        raise ValueError("font has no Apple glyph")
    tile = Image.new("L", (128, 128))
    draw = ImageDraw.Draw(tile)
    l, t, r, b = draw.textbbox((0, 0), glyph, font=font)
    if r - l > 128 or b - t > 128:
        raise ValueError("glyph exceeds the 128 pixel tile")
    draw.text(((128 - r - l) // 2, (128 - b - t) // 2), glyph, font=font, fill=255)
    return tile.tobytes()


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("font", type=Path)
    cli.add_argument("output", type=Path)
    args = cli.parse_args()
    try:
        pixels = render(args.font)
        with args.output.open("xb") as f:
            f.write(pixels)
    except (OSError, ValueError) as e:
        cli.error(str(e))
