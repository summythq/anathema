#!/usr/bin/env python3
"""mkefi.py's sections, on a made-up bare stub."""
import hashlib
import struct

import mkefi


def bare():
    pe = bytearray(0x600)
    struct.pack_into("<I", pe, 0x3C, 0x80)
    pe[0x80:0x84] = b"PE\0\0"
    struct.pack_into("<H", pe, 0x86, 1)  # one section
    struct.pack_into("<H", pe, 0x94, 0xF0)  # optional header size
    struct.pack_into("<H", pe, 0x98, 0x20B)
    struct.pack_into("<II", pe, 0x98 + 32, 0x1000, 0x200)
    struct.pack_into("<I", pe, 0x98 + 60, 0x400)
    struct.pack_into("<8sIIII", pe, 0x98 + 0xF0, b".text", 0x200, 0x1000, 0x200, 0x400)
    return bytes(pe)


linux, initrd = bytes(range(256)) * 5000, b"i" * (mkefi.BLOCK + 1)
pe = mkefi.build(bare(), linux, initrd, "quiet")
table = mkefi.get(pe, ".sums")
assert table[:16] == b"ANXSUMS1" + struct.pack("<II", mkefi.BLOCK, 0)
at = 16
for data in (linux, initrd):
    assert struct.unpack_from("<Q", table, at)[0] == len(data)
    at += 8
    for i in range(0, len(data), mkefi.BLOCK):
        assert table[at:at + 32] == hashlib.sha256(data[i:i + mkefi.BLOCK]).digest()
        at += 32
assert at == len(table)
# a new command line leaves the other three as they are
new = mkefi.add(mkefi.strip(pe, {".cmdline"}), [(".cmdline", b"quiet anathema.safe\0")])
for name in (".linux", ".initrd", ".sums"):
    assert mkefi.get(new, name) == mkefi.get(pe, name)
# building again from a finished file takes the old sections off first
assert mkefi.build(pe, linux, initrd, "quiet") == pe
print("mkefi: ok")
