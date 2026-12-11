#!/usr/bin/env python3
"""Print the UUID of the "macOS Base System" volume (role 1) of the install helper disk. Pure stdlib.

usage: apfs_uuid.py IMAGE [--role N]

IMAGE is the helper's GPT disk (ws_inst.img: the APFS container is the AF0A partition) or a raw container. That UUID
is what the helper stick's boot-uuid= boot argument must be (mk_helper_stick.sh). It is the apfs_vol_uuid field
(offset 240) of the volume superblock; the container walk is apfs_chown.py's.
"""
import mmap
import os
import struct
import sys
import types
import uuid

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import apfs_chown as A

APFS_TYPE = uuid.UUID('7C3457EF-0000-11AA-AA11-00306543ECAC')  # type GUID of an Apple APFS partition


def container_offset(path):
    with open(path, 'rb') as f:
        head = f.read(4096)
        if head[32:36] == b'NXSB':
            return 0
        f.seek(512)
        hdr = f.read(512)
        if hdr[:8] != b'EFI PART':
            sys.exit(f'{path}: neither an APFS container nor a GPT disk')
        lba, n, size = struct.unpack_from('<QII', hdr, 72)
        f.seek(lba * 512)
        tbl = f.read(n * size)
    for i in range(n):
        e = tbl[i * size:(i + 1) * size]
        if uuid.UUID(bytes_le=e[:16]) == APFS_TYPE:
            return struct.unpack_from('<Q', e, 32)[0] * 512
    sys.exit(f'{path}: no APFS partition in the GPT')


def main():
    a = sys.argv[1:]
    if not a or a[0].startswith('-'):
        sys.exit(__doc__)
    role = int(a[2]) if a[1:2] == ['--role'] else 1
    off = container_offset(a[0])
    A.mmap = types.SimpleNamespace(
        mmap=lambda fd, n, access: mmap.mmap(fd, 0, access=access, offset=off),
        ACCESS_READ=mmap.ACCESS_READ, ACCESS_WRITE=mmap.ACCESS_WRITE)
    sb = A.Apfs(a[0], False).volume(role)
    print(str(uuid.UUID(bytes=bytes(sb[240:256]))).upper())


main()
