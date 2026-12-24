"""Writes src/font.rs from the installer's Martian Mono. Needs Pillow. Run in this folder."""
from PIL import Image, ImageDraw, ImageFont

W, H = 14, 28
font = ImageFont.truetype("../installer/assets/fonts/MartianMono87.ttf", 18)
rows = []
for c in range(32, 127):
    image = Image.new("L", (W, H), 0)
    draw = ImageDraw.Draw(image)
    draw.text(((W - draw.textlength(chr(c), font=font)) / 2, 3), chr(c), font=font, fill=255)
    rows.append([sum(1 << x for x in range(W) if image.getpixel((x, y)) > 110) for y in range(H)])
head = ("// Martian Mono (SIL Open Font License 1.1, see ../installer/assets/fonts/OFL-martian-mono.txt), ASCII 32 to 126 as\n"
        "// one-bit 14 x 28 cells. Made with make-font.py.\npub const W: usize = 14;\npub const H: usize = 28;\npub const GLYPHS: [[u16; H]; 95] = [\n")
open("src/font.rs", "w").write(head + "".join("    [%s],\n" % ",".join(map(str, r)) for r in rows) + "];\n")
