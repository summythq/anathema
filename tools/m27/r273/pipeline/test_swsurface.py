#!/usr/bin/env python3
"""gen_cache.py's bytes for fix273fl are swsurface.s linked to 26C62's addresses. Needs GNU as, ld and objcopy."""
import os
import shutil
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
FUNCTION = 0x7ff811333a62
TARGETS = {'IOSurfaceLock': 0x7ff81154096c, 'IOSurfaceGetBaseAddress': 0x7ff8115408c4, 'IOSurfaceGetBytesPerRow': 0x7ff8115408dc,
           'IOSurfaceGetWidth': 0x7ff811540942, 'IOSurfaceGetHeight': 0x7ff811540900, 'CFRetain': 0x7ff81153f880,
           'create_surface_from_data': 0x7ff81133393c, 'track_surface': 0x7ff811277f9c}


@unittest.skipUnless(all(map(shutil.which, ('as', 'ld', 'objcopy'))), 'needs GNU binutils')
class SwSurface(unittest.TestCase):
    def test_bytes_are_the_source(self):
        with tempfile.TemporaryDirectory() as tmp:
            o, elf, out = (os.path.join(tmp, n) for n in ('o', 'elf', 'bin'))
            subprocess.run(['as', '--64', os.path.join(HERE, 'swsurface.s'), '-o', o], check=True)
            subprocess.run(['ld', o, '-o', elf, f'-Ttext={FUNCTION:#x}', '-e', f'{FUNCTION:#x}', *(f'--defsym={k}={v:#x}' for k, v in TARGETS.items())], check=True)
            subprocess.run(['objcopy', '-O', 'binary', '-j', '.text', elf, out], check=True)
            with open(out, 'rb') as f:
                code = f.read()
        self.assertLessEqual(len(code), 164)
        with open(os.path.join(HERE, 'gen_cache.py')) as f:
            self.assertIn(f"'{code.hex()}'", f.read())


if __name__ == '__main__':
    unittest.main()
