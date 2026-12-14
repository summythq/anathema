"""Exercise recovery on disposable images. Linux CI also runs the real GPT appender."""
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import uuid
import zlib

import add_bootlog
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "pipeline"))
import gpt_wrap as gpt

MIB = 1 << 20
START = 208 * MIB


def image(path, real):
    head, tail = path.parent / "head", path.parent / "tail"
    gpt.diskutil_layout(head, tail, START // 512)
    with path.open("xb") as f:
        f.write(head.read_bytes())
        f.seek(201 * MIB)
        f.write(b"preserve this")
        f.seek(START - 33 * 512)
        f.write(tail.read_bytes())
    if real:
        add_bootlog.append(path)
        subprocess.run(["sgdisk", "-v", str(path)], check=True)
    else:
        # Matching GPT copies for platforms without Linux's GPT utilities.
        with path.open("r+b") as f:
            f.truncate(START + 65 * MIB)
            f.seek(1024)
            table = bytearray(f.read(16384))
            table[256:384] = gpt.entry(uuid.UUID(add_bootlog.TYPE), START // 512,
                                      (START + 64 * MIB) // 512 - 1, "ANATHEMA-LOG")
            n = (START + 65 * MIB) // 512
            f.seek(512)
            disk_id = uuid.uuid4()
            f.write(gpt.header(1, n-1, 34, n-34, disk_id, 2, zlib.crc32(table)))
            f.write(table)
            f.seek(-33 * 512, 2)
            f.write(table)
            f.write(gpt.header(n-1, 1, 34, n-34, disk_id, n-33, zlib.crc32(table)))
            for base in (START, START + 32 * MIB):
                f.seek(base)
                f.write(b"ANATHEMA-BOOTLOG-V1")


def snapshot(f, number, data, complete=True):
    base = START + (number - 1) % 2 * 32 * MIB
    stamp = struct.pack("<QII", number, len(data), zlib.crc32(data))
    f.seek(base + 4096)
    f.write(stamp)
    f.seek(base + 8192)
    f.write(data)
    if complete:
        f.seek(base + 32 * MIB - 4096)
        f.write(stamp)


def check_recovery(exe, real):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "test stick.img"
        image(path, real)
        command = [exe, "recover-disk", str(path)]
        with path.open("r+b") as f:
            f.seek(201 * MIB)
            assert f.read(13) == b"preserve this"
            snapshot(f, 1, b"first")
            snapshot(f, 2, b"second")
            snapshot(f, 3, b"interrupted", complete=False)
        assert subprocess.check_output(command) == b"second"
        with path.open("r+b") as f:
            snapshot(f, 3, b"complete")
        assert subprocess.check_output(command) == b"complete"
        with path.open("r+b") as f:
            f.seek(1024)
            f.write(b"bad table")
        recovered = subprocess.run(command, capture_output=True, check=True)
        assert recovered.stdout == b"complete" and b"backup GPT" in recovered.stderr
        with path.open("r+b") as f:
            f.seek(-33 * 512, 2)
            f.write(b"bad backup")
        assert subprocess.run(command, capture_output=True).returncode != 0


if __name__ == "__main__":
    check_recovery(sys.argv[1], "--with-sgdisk" in sys.argv)
