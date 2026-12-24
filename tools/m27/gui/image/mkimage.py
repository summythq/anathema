#!/usr/bin/env python3
"""Makes the USB stick image: a GPT disk with one FAT32 EFI system partition labelled ANATHEMA.

    mkimage.py --efi installer.efi --pack wifi.sqfs --id IMAGE-ID [--licenses DIR] [--cmdline "..."] --out stick.img

On it: EFI/BOOT/BOOTX64.EFI (the installer), anathema/wifi.sqfs (the firmware pack), anathema/image-id (how the
running installer recognises its own stick), anathema/cmdline.txt (kernel arguments, empty but for a note),
LICENSES/ (the firmware licences). Needs mtools; no root, no loop device.
"""
import argparse
import hashlib
import os
import struct
import subprocess
import sys
import tempfile
import uuid
import zlib

MIB = 1 << 20


def guid(s):
    h = bytes.fromhex(s.replace("-", ""))
    return h[3::-1] + h[5:3:-1] + h[7:5:-1] + h[8:]


def ids(image_id):
    """The disk's and the partition's GUID: from the image id, so the same build gives the same image, but never the same
    one twice, because Windows takes a disk offline ("Collision") when its GUID is also its partition's."""
    return [uuid.UUID(bytes=hashlib.sha256(f"{what} {image_id}".encode()).digest()[:16], version=4).bytes_le for what in ("disk", "partition")]


def gpt(sectors, first, last, disk_id, part_id):
    entries = bytearray(128 * 128)
    struct.pack_into("<16s16sQQQ", entries, 0, guid("C12A7328-F81F-11D2-BA4B-00A0C93EC93B"), part_id, first, last, 0)
    entries[56:56 + 16] = "ANATHEMA".encode("utf-16-le")

    def header(this, other, table):
        h = bytearray(512)
        struct.pack_into("<8sIIIIQQQQ16sQIII", h, 0, b"EFI PART", 0x10000, 92, 0, 0, this, other, 34, sectors - 34, disk_id, table, 128, 128, zlib.crc32(entries))
        struct.pack_into("<I", h, 16, zlib.crc32(h[:92]))
        return bytes(h)
    mbr = bytearray(512)
    struct.pack_into("<BBBBBBBBII", mbr, 446, 0, 0, 2, 0, 0xEE, 0xFF, 0xFF, 0xFF, 1, min(sectors - 1, 0xFFFFFFFF))
    mbr[510:512] = b"\x55\xAA"
    return bytes(mbr) + header(1, sectors - 1, 2) + bytes(entries), bytes(entries) + header(sectors - 1, 1, sectors - 33)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--efi", required=True)
    ap.add_argument("--pack")
    ap.add_argument("--id", required=True)
    ap.add_argument("--licenses")
    ap.add_argument("--cmdline", default="")
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    payload = os.path.getsize(a.efi) + (os.path.getsize(a.pack) if a.pack else 0)
    # the files, FAT's own tables and a little room for cmdline.txt edits; FAT32 needs at least about 33 MiB
    part = max(-(-(payload + payload // 50 + 6 * MIB) // MIB), 40) * MIB
    total = part + 2 * MIB
    sectors = total // 512
    first, last = 2048, 2048 + part // 512 - 1
    disk_id, part_id = ids(a.id)
    front, back = gpt(sectors, first, last, disk_id, part_id)
    with open(a.out, "wb") as f:
        f.truncate(total)
        f.write(front)
        f.seek((sectors - 33) * 512)
        f.write(back)
    fat = f"{a.out}@@{first * 512}"
    run = lambda *c: subprocess.run(c, check=True, env={**os.environ, "MTOOLS_SKIP_CHECK": "1"})
    run("mformat", "-i", fat, "-F", "-T", str(part // 512), "-h", "255", "-s", "63", "-v", "ANATHEMA", "-N", disk_id[:4].hex(), "::")
    run("mmd", "-i", fat, "::EFI", "::EFI/BOOT", "::anathema")
    run("mcopy", "-i", fat, a.efi, "::EFI/BOOT/BOOTX64.EFI")
    if a.pack:
        run("mcopy", "-i", fat, a.pack, "::anathema/wifi.sqfs")
    with tempfile.TemporaryDirectory() as tmp:
        idf, cmd = os.path.join(tmp, "image-id"), os.path.join(tmp, "cmdline.txt")
        open(idf, "w").write(a.id + "\n")
        open(cmd, "w").write("# Kernel arguments for the Anathema installer, one or more a line.\r\n# The debug port (see the README) is switched on here and nowhere else, for example:\r\n# anathema.debug=7000,choose-a-long-token\r\n" + (a.cmdline + "\r\n" if a.cmdline else ""))
        run("mcopy", "-i", fat, idf, "::anathema/image-id")
        run("mcopy", "-i", fat, cmd, "::anathema/cmdline.txt")
    if a.licenses and os.path.isdir(a.licenses):
        run("mmd", "-i", fat, "::LICENSES")
        for name in sorted(os.listdir(a.licenses)):
            run("mcopy", "-i", fat, os.path.join(a.licenses, name), "::LICENSES/" + name)
    print(f"{a.out}: {total / MIB:.0f} MiB")


if __name__ == "__main__":
    main()
