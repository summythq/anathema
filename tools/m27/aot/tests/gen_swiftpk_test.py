#!/usr/bin/env python3
"""gen_swiftpk.py's reading of the callees' stack loads, on the instructions of RemindersUICore's ListInfo.init (27.3).
Run: python3 tests/gen_swiftpk_test.py"""
import importlib.util, os, sys

sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location('g', os.path.join(os.path.dirname(__file__), '..', 'gen_swiftpk.py'))
g = importlib.util.module_from_spec(spec)
spec.loader.exec_module(g)

# x86: two Bools, a String read with one 16-byte load (slots 4 and 5), a Bool.
x86 = ['movzbl\t0x20(%rbp), %ecx', 'movzbl\t0x28(%rbp), %ecx', 'movaps\t0x30(%rbp), %xmm0', 'movzbl\t0x40(%rbp), %ecx', 'retq']
# arm64 packs the two Bools into one word: 0, 1, then the String at 8 and 16, the last Bool at 24.
arm = ['ldrb\tw8, [x29, #0x10]', 'ldrb\tw9, [x29, #0x11]', 'ldp\tx10, x11, [x29, #0x18]', 'ldrb\tw12, [x29, #0x28]', 'retab']

assert g.x86_loads(x86) == {0x20: 1, 0x28: 1, 0x30: 8, 0x38: 8, 0x40: 1}, g.x86_loads(x86)
got = g.layout(x86, arm)
assert got == ((2, 0, 1), (3, 1, 1), (4, 8, 8), (5, 16, 8), (6, 24, 1)), got
for mn in ('movups', 'movdqu', 'vmovups'):
    assert g.x86_loads([mn + '\t0x70(%rbp), %xmm1']) == {0x70: 8, 0x78: 8}, mn
print('ok')
