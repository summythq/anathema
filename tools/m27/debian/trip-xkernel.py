#!/usr/bin/env python3
"""Tripwire for the post-login freeze (boot175, bootaot3): make the 26B131 xkernel's interrupt trampoline halt
instead of storming when it is entered from kernel mode with a user GS base.

The freeze is a recursive page fault: _idt64_page_fault -> common path at __HIB 0x1027cf -> jmp *idt64_hndl_table0
lands at RIP 0x8; the fault frames run down the trampoline stack and overwrite the table, so the first frame is
lost. This replaces `lea idt64_hndl_table0(%rip),%rax; jmp *(%rax)` at 0x1027f0 with a jmp to a cave after __HIB
__text (0x104600) that reads MSR_GS_BASE and does cli;hlt if it is not a kernel address, else carries on as before.
usage: trip-xkernel.py xkernel xkernel.trip
"""
import struct, sys
src, dst = sys.argv[1], sys.argv[2]
d = bytearray(open(src, 'rb').read())
def hib_fileoff(d):   # file offset of __HIB (vm 0xffffff8000100000): 0xfef000 in 27.2.1, 0xff3000 in 27.3
    off = 32
    for _ in range(struct.unpack_from('<I', d, 16)[0]):
        cmd, sz = struct.unpack_from('<II', d, off)
        if cmd == 0x19 and d[off + 8:off + 24].rstrip(b'\0') == b'__HIB':
            return struct.unpack_from('<Q', d, off + 40)[0]
        off += sz
    raise SystemExit('no __HIB segment')
BASE = hib_fileoff(d)
off = lambda va: BASE + (va - 0x100000)
site, cave, table0 = 0x1027f0, 0x104600, 0x10b000
assert d[off(site):off(site) + 16].hex() == '488d0509880000ff2090909090909090', 'unexpected bytes at site'
assert not any(d[off(cave):off(cave) + 32]), 'cave not empty'
d[off(site):off(site) + 16] = b'\xe9' + struct.pack('<i', cave - (site + 5)) + b'\x90' * 11
# push rcx; push rdx; mov ecx,0xc0000101; rdmsr; test edx,0x80000000; pop rdx; pop rcx; jz bad;
# lea table0(%rip),%rax; jmp *(%rax); bad: cli; hlt; jmp .-3
code = bytes.fromhex('5152b9010100c00f32f7c2000000805a597409') + b'\x48\x8d\x05' + \
    struct.pack('<i', table0 - (cave + 26)) + bytes.fromhex('ff20faf4ebfd')
assert len(code) == 32
d[off(cave):off(cave) + 32] = code
open(dst, 'wb').write(d)
print('wrote', dst)
