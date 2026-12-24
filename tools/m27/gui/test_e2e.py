#!/usr/bin/env python3
"""looks_like of e2e.py on drawn screens (real ones show Apple's artwork, so none is kept here): python3 test_e2e.py"""
import os
import random
import sys
import tempfile
import unittest
from importlib.machinery import SourceFileLoader
from pathlib import Path

sys.dont_write_bytecode = True
e2e = SourceFileLoader("e2e", str(Path(__file__).resolve().parent / "e2e.py")).load_module()


class Screen:
    def __init__(self, w=1280, h=800, colour=(0, 0, 0)):
        self.w, self.h, self.px = w, h, bytearray(bytes(colour) * (w * h))

    def box(self, x, y, w, h, colour):
        for r in range(y, y + h):
            self.px[3 * (r * self.w + x):3 * (r * self.w + x + w)] = bytes(colour) * w
        return self

    def wallpaper(self):
        r = random.Random(1)
        for y in range(0, self.h, 9):
            x = 0
            while x < self.w:  # patches of any width: a wallpaper has no rhythm
                n = min(5 + r.randrange(40), self.w - x)
                self.box(x, y, n, min(9, self.h - y), (150 + r.randrange(80), 90 + r.randrange(60), 40 + r.randrange(60)) if y > self.h // 2 else (200, 150, 110))
                x += n
        return self

    def dock(self, icons=20, size=44, gap=11):
        left = (self.w - icons * (size + gap)) // 2
        self.box(left - 8, self.h - 64, icons * (size + gap) + 8, 60, (130, 130, 130))
        r = random.Random(2)
        for i in range(icons):
            self.box(left + i * (size + gap), self.h - 56, size, size, [r.choice((30, 90, 250)) for _ in range(3)])
        return self

    def text(self, x, y, n, colour, w=2, h=10):
        for i in range(n):
            self.box(x + i * 2 * w, y, w, h, colour)
        return self

    def menu_bar(self, back=(240, 240, 240), ink=(0, 0, 0)):
        self.box(0, 0, self.w, 24, back)
        for i in range(6):
            self.text(20 + 45 * i, 7, 8, ink)
        return self

    def login(self, ink):
        self.text(self.w // 2 - 80, 90, 16, ink, w=5, h=50)
        for y in (660, 690, 710, 725):
            self.text(self.w // 2 - 50, y, 25, ink)
        return self

    def look(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "s.ppm")
            Path(p).write_bytes(b"P6\n%d %d\n255\n" % (self.w, self.h) + self.px)
            m = e2e.looks_like(p)
        return e2e.says(m)


class LooksLike(unittest.TestCase):
    def test_desktop_on_any_wallpaper(self):
        for back in (Screen(), Screen(colour=(255, 255, 255)), Screen().wallpaper(), Screen(1920, 1080).wallpaper()):
            self.assertEqual(back.dock().menu_bar().look(), "desktop")

    def test_dark_menu_bar(self):
        self.assertEqual(Screen().wallpaper().dock().menu_bar((30, 30, 50), (255, 255, 255)).look(), "desktop")

    def test_dark_window_over_the_desktop(self):
        self.assertEqual(Screen().wallpaper().dock().menu_bar().box(0, 24, 1280, 700, (35, 40, 55)).look(), "desktop")

    def test_menu_bar_that_comes_late(self):
        self.assertEqual(Screen().wallpaper().dock().look(), "desktop, no menu bar")

    def test_not_yet_a_desktop(self):
        self.assertEqual(Screen().wallpaper().look(), "no Dock")
        self.assertEqual(Screen().wallpaper().menu_bar().look(), "no Dock")
        self.assertEqual(Screen().menu_bar().look(), "no Dock")

    def test_black_screen(self):
        self.assertEqual(Screen().look(), "dark")

    def test_login_window_in_grey_white_and_black(self):
        for back, ink in (((170, 170, 170), (40, 40, 40)), ((228, 228, 228), (40, 40, 40)), ((0, 0, 0), (70, 70, 70))):
            self.assertEqual(Screen(colour=back).login(ink).look(), "login window")


if __name__ == "__main__":
    unittest.main()
