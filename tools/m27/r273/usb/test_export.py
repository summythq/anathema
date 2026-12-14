"""Exercise export-disk on temporary files only, including a fragmented FAT32 ESP."""
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import uuid
import zlib

from test_bootlog import MIB, START, gpt, image, snapshot

ESP = 40 * 512
FAT = ESP + 32 * 512
DATA = FAT + 3200 * 512
END = 0x0fffffff


def put(f, offset, data):
    f.seek(offset)
    f.write(data)


def entry(name, cluster, size, attr=32):
    return struct.pack("<11sB14xHI", name, attr, cluster, size)


def long_name(name, alias):
    checksum = 0
    for byte in alias:
        checksum = (((checksum & 1) << 7) + (checksum >> 1) + byte) & 255
    raw = (name + "\0").encode("utf-16le").ljust(52, b"\xff")
    for n in (2, 1):
        part = raw[(n-1)*26:n*26]
        yield struct.pack("<B10sBBB12sH4s", 66 if n == 2 else 1, part[:10],
                          15, 0, checksum, part[10:22], 0, part[22:])


def make_esp(f):
    boot = bytearray(512)
    struct.pack_into("<HBHB", boot, 11, 512, 1, 32, 1)
    struct.pack_into("<III", boot, 32, 200 * MIB // 512, 3200, 0)
    struct.pack_into("<I", boot, 44, 2)
    boot[510:] = b"\x55\xaa"
    put(f, ESP, boot)
    put(f, FAT, struct.pack("<12I", 0xffffff8, END, END, 9, 8, END, END,
                            END, END, END, END, END))
    put(f, DATA, entry(b"ANATHEMA   ", 3, 0, 16))
    alias = b"KERNEL~1LOG"
    last, first = long_name("kernel-prev.log", alias)
    # VFAT name crosses a directory cluster boundary, boot.log is fragmented.
    put(f, DATA + 512, entry(b"BOOT    LOG", 4, 515) +
        entry(b"REPORT  TXT", 5, 6) + entry(b"XARGS   TXT", 6, 7) +
        (b"\xe5" + bytes(31))*12 + last)
    put(f, DATA + 7*512, first + entry(alias, 7, 6) +
        entry(b"EARLY1  LOG", 10, 5) + entry(b"BOOT-TRYLOG", 11, 5))
    for c, data in [(4, b"A"*512), (8, b"end/slack"), (5, b"report"),
                    (6, b"private"), (7, b"kernel"), (10, b"early"), (11, b"trial")]:
        put(f, DATA + (c-2)*512, data)


def check(exe):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        disk = root / "test stick.img"
        image(disk, False)

        early = root / "journal"
        early.mkdir()
        (early / "early0.log").mkdir()
        with (early / "early1.log").open("wb") as f:
            f.truncate(4 * MIB + 1)
        journal = [exe, "recover-early", early]
        assert subprocess.run(journal, capture_output=True).returncode
        save = b"xboot early v1 save 9\nreading kernel\n"
        save += f"crc32 {zlib.crc32(save):08x}\n".encode()
        (early / "early2.log").write_bytes(save)
        recovered = subprocess.run(journal, capture_output=True, check=True)
        assert recovered.stdout == save
        assert b"early0.log" in recovered.stderr and b"early1.log" in recovered.stderr

        def export(folder, expected=None):
            dest = root / folder
            result = subprocess.run([exe, "export-disk", disk, dest], capture_output=True, timeout=20)
            if expected is None:
                assert result.returncode != 0 and not dest.exists(), result.stderr
            else:
                assert result.returncode == 0, result.stderr
                assert {p.name: p.read_bytes() for p in dest.iterdir()} == expected
            return result.stderr

        def digest():
            with disk.open("rb") as f:
                h = hashlib.sha256()
                for block in iter(lambda: f.read(MIB), b""):
                    h.update(block)
                return h.digest()

        export("empty")
        assert subprocess.run([exe, "export-disk", disk, root / "unused", "extra"],
                              capture_output=True).returncode
        assert not (root / "unused").exists()
        with disk.open("r+b") as f:
            make_esp(f)
            snapshot(f, 1, b"good")
            snapshot(f, 2, b"torn", complete=False)
        before = digest()
        logs = {"boot.log": b"A"*512+b"end", "kernel-prev.log": b"kernel",
                "report.txt": b"report", "early1.log": b"early", "boot-try.log": b"trial"}
        export("new folder", {**logs, "bootlog.txt": b"good"})
        existing = root / "new folder"
        (existing / "boot.log").write_bytes(b"keep")
        assert subprocess.run([exe, "export-disk", disk, existing], capture_output=True).returncode
        assert (existing / "boot.log").read_bytes() == b"keep" and digest() == before

        # A corrupt header can be recovered using only the last sector. If the
        # primary header survives, a backup from a different disk must fail.
        n = disk.stat().st_size // 512
        with disk.open("r+b") as f:
            f.seek(512)
            primary = f.read(512)
            table = f.read(16384)
            f.seek(-512, 2)
            backup = f.read(512)
            put(f, 512, b"broken")
        damaged_hash = digest()
        assert b"backup GPT" in export("backup", {**logs, "bootlog.txt": b"good"})
        assert digest() == damaged_hash
        with disk.open("r+b") as f:
            put(f, 512, primary)
            put(f, 1024, b"broken")
            put(f, (n-1)*512, gpt.header(n-1, 1, 34, n-34, uuid.uuid4(), n-33, zlib.crc32(table)))
        export("foreign backup")
        with disk.open("r+b") as f:
            put(f, 512, b"broken")
            put(f, (n-1)*512, gpt.header(n-1, 1, 34, n-32, uuid.uuid4(), n-33, zlib.crc32(table)))
        export("backup metadata overlap")
        with disk.open("r+b") as f:
            put(f, 512, primary)
            put(f, 1024, table)
            put(f, (n-1)*512, backup)
        assert digest() == before

        # A bad marker in the other slot must not hide a verified snapshot.
        with disk.open("r+b") as f:
            put(f, START + 32 * MIB, b"bad marker")
        before = digest()
        assert b"slot 2" in export("one slot", {**logs, "bootlog.txt": b"good"})
        assert subprocess.check_output([exe, "recover-disk", disk]) == b"good"
        assert digest() == before
        with disk.open("r+b") as f:
            put(f, START + 32 * MIB, b"ANATHEMA-BOOTLOG-V1")
            put(f, START, b"bad marker")
        assert b"Skipping userspace" in export("only EFI", logs)
        with disk.open("r+b") as f:
            put(f, FAT + 4*4, struct.pack("<I", 4))  # cycle
            put(f, FAT + 5*4, struct.pack("<I", 900000))  # outside volume
            put(f, DATA + 7*512 + 13, b"\x00")  # bad long name checksum
            put(f, DATA + 7*512 + 64 + 28, struct.pack("<I", 0xffffffff))
        export("damaged", {"boot-try.log": b"trial"})
        with disk.open("r+b") as f:
            put(f, START, b"ANATHEMA-BOOTLOG-V1")
            put(f, ESP + 32, struct.pack("<I", 0xffffffff))
        export("only snapshot", {"bootlog.txt": b"good"})

        with disk.open("rb") as f:
            f.seek(1024)
            table = bytearray(f.read(16384))
        def set_table():
            with disk.open("r+b") as f:
                put(f, 512, gpt.header(1, n-1, 34, n-34, uuid.uuid4(), 2, zlib.crc32(table)))
                put(f, 1024, table)

        table[384:512] = gpt.entry(gpt.ESP_TYPE, 34, 39, "second ESP")
        set_table()
        export("ambiguous")
        assert subprocess.check_output([exe, "recover-disk", disk]) == b"good"
        table[384:512] = gpt.entry(gpt.APFS_TYPE, 39, 45, "overlap")
        set_table()
        export("overlap")
        table[384:512] = table[256:384] = bytes(128)
        set_table()
        with disk.open("r+b") as f:
            make_esp(f)
        export("standard stick", logs)
        if "--with-mtools" in sys.argv:
            # Independent writer, two FAT copies and 1 KiB clusters.
            volume = root / "efi.img"
            subprocess.run(["mkfs.vfat", "-C", "-F", "32", "-s", "2", volume, "204800"], check=True)
            subprocess.run(["mmd", "-i", volume, "::/anathema"], check=True)
            for name, data in logs.items():
                (root / name).write_bytes(data)
                subprocess.run(["mcopy", "-i", volume, root / name, "::/anathema/"], check=True)
            with disk.open("r+b") as f, volume.open("rb") as src:
                f.seek(ESP)
                while block := src.read(MIB):
                    f.write(block)
            export("mtools", logs)
            if os.name == "posix":
                assert (root / "mtools").stat().st_mode & 0o077 == 0


if __name__ == "__main__":
    check(sys.argv[1])
