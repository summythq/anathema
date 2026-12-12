#!/usr/bin/env python3
"""Wrap a raw APFS container into the install helper's GPT disk (what sgdisk does in debian/mk_helper.sh). Pure stdlib.

usage: gpt_wrap.py OUT.img --apfs CONTAINER --esp ESP.img [--esp-mib 200] [--pad-mib 4]
       gpt_wrap.py --diskutil HEAD.bin TAIL.bin --sectors N      (layout of "diskutil eraseDisk APFS M27 GPT", step 82)

Layout of the original helper: protective MBR, GPT (128 entries), p1 "ESP" (type EF00, sector 2048, ESP.img, which
must be --esp-mib MiB), p2 "anathema-root" (type AF0A = Apple APFS, from the next 1 MiB boundary to the last usable
sector, the container at its start), backup GPT at the end. The disk is --esp-mib + container + --pad-mib MiB, as
mk_helper.sh sizes it. Disk and partition GUIDs are random, as sgdisk makes them.
"""
import argparse
import os
import struct
import uuid
import zlib

SECTOR = 512
ESP_TYPE = uuid.UUID('C12A7328-F81F-11D2-BA4B-00A0C93EC93B')
APFS_TYPE = uuid.UUID('7C3457EF-0000-11AA-AA11-00306543ECAC')
ENTRIES, ENTRY_SIZE = 128, 128
ALIGN = 2048    # sectors, 1 MiB


def chs(lba):
    c, rest = divmod(lba, 255 * 63)
    if c > 1023:
        return b'\xff\xff\xff'
    h, s = divmod(rest, 63)
    return bytes([h, ((c >> 2) & 0xC0) | (s + 1), c & 0xFF])


def entry(ptype, first, last, name):
    return (ptype.bytes_le + uuid.uuid4().bytes_le + struct.pack('<QQQ', first, last, 0)
            + name.encode('utf-16le').ljust(72, b'\0'))


def header(cur, bak, first, last, disk, ent_lba, ent_crc):
    h = struct.pack('<8sIIIIQQQQ16sQIII', b'EFI PART', 0x10000, 92, 0, 0, cur, bak, first, last, disk.bytes_le,
                    ent_lba, ENTRIES, ENTRY_SIZE, ent_crc)
    h = h[:16] + struct.pack('<I', zlib.crc32(h)) + h[20:]
    return h.ljust(SECTOR, b'\0')


def copy(src, dst, off):
    dst.seek(off)
    with open(src, 'rb') as f:
        while True:
            b = f.read(4 << 20)
            if not b:
                break
            dst.write(b)


def diskutil_layout(head, tail, n):
    """The reference target disk (what diskutil makes): p1 "EFI System Partition" LBA 40..409639, p2 (APFS, no name) from
    LBA 409640, a multiple of 8 sectors long, ending before the last usable sector. Writes LBA 0..39 (protective MBR,
    GPT header, entries) to HEAD and the last 33 sectors (entries + backup header) to TAIL; the caller places them."""
    last_usable = n - 34
    p1 = (40, 40 + (200 << 20) // SECTOR - 1)
    p2_first = p1[1] + 1
    p2 = (p2_first, p2_first + (last_usable + 1 - p2_first) // 8 * 8 - 1)
    table = (entry(ESP_TYPE, *p1, 'EFI System Partition') + entry(APFS_TYPE, *p2, '')).ljust(ENTRIES * ENTRY_SIZE, b'\0')
    crc, disk = zlib.crc32(table), uuid.uuid4()
    mbr = bytearray(SECTOR)
    mbr[446:462] = b'\x00\x00\x02\x00\xee' + chs(n - 1) + struct.pack('<II', 1, min(n - 1, 0xFFFFFFFF))
    mbr[510:512] = b'\x55\xaa'
    open(head, 'wb').write((bytes(mbr) + header(1, n - 1, 34, last_usable, disk, 2, crc) + table).ljust(40 * SECTOR, b'\0'))
    open(tail, 'wb').write(table + header(n - 1, 1, 34, last_usable, disk, n - 33, crc))
    print(f'p1 {p1[0]}..{p1[1]}, p2 {p2[0]}..{p2[1]} ({(p2[1] - p2[0] + 1) // 8} blocks of 4096), disk {n} sectors')


def main():
    if len(os.sys.argv) > 1 and os.sys.argv[1] == '--diskutil':
        ap = argparse.ArgumentParser()
        ap.add_argument('head')
        ap.add_argument('tail')
        ap.add_argument('--sectors', type=int, required=True)
        a = ap.parse_args(os.sys.argv[2:])
        return diskutil_layout(a.head, a.tail, a.sectors)
    ap = argparse.ArgumentParser()
    ap.add_argument('out')
    ap.add_argument('--apfs', required=True)
    ap.add_argument('--esp', required=True)
    ap.add_argument('--esp-mib', type=int, default=200)
    ap.add_argument('--pad-mib', type=int, default=4)
    a = ap.parse_args()
    esp_bytes = a.esp_mib << 20
    if os.path.getsize(a.esp) != esp_bytes:
        raise SystemExit(f'{a.esp} is not {a.esp_mib} MiB')
    rsize = os.path.getsize(a.apfs)
    total = esp_bytes + rsize + (a.pad_mib << 20)
    n = total // SECTOR
    last_usable = n - 34
    p1 = (ALIGN, ALIGN + esp_bytes // SECTOR - 1)
    p2_first = -(-(p1[1] + 1) // ALIGN) * ALIGN
    p2 = (p2_first, last_usable)
    if (p2[1] - p2[0] + 1) * SECTOR < rsize:
        raise SystemExit('the container does not fit the partition')
    table = (entry(ESP_TYPE, *p1, 'ESP') + entry(APFS_TYPE, *p2, 'anathema-root')).ljust(ENTRIES * ENTRY_SIZE, b'\0')
    ent_crc = zlib.crc32(table)
    disk = uuid.uuid4()
    mbr = bytearray(SECTOR)
    mbr[446:462] = b'\x00\x00\x02\x00\xee' + chs(n - 1) + struct.pack('<II', 1, min(n - 1, 0xFFFFFFFF))
    mbr[510:512] = b'\x55\xaa'
    with open(a.out, 'wb') as f:
        f.truncate(total)
        f.write(mbr)
        f.write(header(1, n - 1, 34, last_usable, disk, 2, ent_crc))
        f.write(table)
        copy(a.esp, f, p1[0] * SECTOR)
        copy(a.apfs, f, p2[0] * SECTOR)
        f.seek((n - 33) * SECTOR)
        f.write(table)
        f.write(header(n - 1, 1, 34, last_usable, disk, n - 33, ent_crc))
    print(f'{a.out} ({total} bytes): p1 start {p1[0]} end {p1[1]}, p2 start {p2[0]} end {p2[1]}, APFS {rsize} bytes')


if __name__ == '__main__':
    main()
