"""Tests for accel_no_amfi_wait.py on a hand-made Mach-O, so they run anywhere with no Apple files:
cd tools/m27/kext && python3 -m unittest test_accel_no_amfi_wait"""
import struct, unittest

import accel_no_amfi_wait as anw

VMADDR, FILEOFF = 0x1000, 0x200


def macho(code, name=anw.SYMBOL, symaddr=VMADDR + 4, ntype=0x0F):
    """header + one segment + LC_SYMTAB; code at FILEOFF (= VMADDR), one symbol"""
    strtab = b'\0' + name + b'\0'
    symoff = FILEOFF + len(code)
    stroff = symoff + 16
    seg = struct.pack('<II16sQQQQiiII', 0x19, 72, b'__TEXT', VMADDR, len(code), FILEOFF, len(code), 5, 5, 0, 0)
    sym = struct.pack('<IIIIII', 0x2, 24, symoff, 1, stroff, len(strtab))
    head = struct.pack('<IiiIIIII', anw.MH_MAGIC_64, anw.CPU_X86_64, 3, 0xB, 2, len(seg) + len(sym), 0, 0)
    d = (head + seg + sym).ljust(FILEOFF, b'\0') + code
    return d + struct.pack('<IBBHQ', 1, ntype, 1, 0, symaddr) + strtab


FUNC = b'\x90' * 4 + anw.PROLOGUE + b'\x41\x57\x41\x56'


class Patch(unittest.TestCase):
    def test_stubs_the_function_and_nothing_else(self):
        d = macho(FUNC)
        new, what = anw.patch(d)
        self.assertEqual(what, 'patched')
        self.assertEqual(new[FILEOFF + 4:FILEOFF + 7], anw.STUB)
        self.assertEqual(len(new), len(d))
        diff = [i for i in range(len(d)) if d[i] != new[i]]
        self.assertTrue(diff and min(diff) >= FILEOFF + 4 and max(diff) < FILEOFF + 7)

    def test_second_run_changes_nothing(self):
        once, _ = anw.patch(macho(FUNC))
        twice, what = anw.patch(once)
        self.assertEqual((twice, what), (once, 'already patched'))

    def test_refuses_an_unexpected_prologue(self):
        with self.assertRaisesRegex(ValueError, 'another build'):
            anw.patch(macho(b'\x90' * 4 + b'\x0f\x0b' * 4))

    def test_refuses_a_missing_or_undefined_symbol(self):
        with self.assertRaisesRegex(ValueError, 'not found'):
            anw.patch(macho(FUNC, name=b'__ZN14IOAccelShared220doesEntitlementExistEPKc'))
        with self.assertRaisesRegex(ValueError, 'not found'):
            anw.patch(macho(FUNC, ntype=0x01))  # N_UNDF | N_EXT: an import, not the function

    def test_refuses_other_files(self):
        with self.assertRaisesRegex(ValueError, 'thin x86_64'):
            anw.patch(b'\xca\xfe\xba\xbe' + b'\0' * 60)


if __name__ == '__main__':
    unittest.main()
