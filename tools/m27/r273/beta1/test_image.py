"""Run beta1's image-only producer and the shipping reader on an empty test volume."""
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import uuid
import zlib


def check(core, reader):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        esp = root / "esp"
        (esp / "anathema").mkdir(parents=True)
        (esp / "EFI/BOOT").mkdir(parents=True)
        (esp / "EFI/BOOT/BOOTX64.EFI").write_bytes(b"test")
        for name in ("xargs.txt", "xbootlog", "xreport"):
            (esp / "anathema" / name).write_bytes(b"test")
        with (root / "apfs.img").open("wb") as f:
            f.write(b"sentinel")
            f.truncate(4 << 20)
        image = root / "diagnostic.img"
        disk = "image:" + str(image)
        subprocess.run([core, "write-stick", "--out", root, "--disk", disk, "--confirm", disk],
                       check=True, stdout=subprocess.DEVNULL)
        assert image.stat().st_size == 270 << 20
        with image.open("r+b") as f:
            f.seek(1024)
            entries = f.read(16384)
            f.seek(-33 * 512, 2)
            assert f.read(16384) == entries
            assert uuid.UUID(bytes_le=entries[256:272]) == uuid.UUID("6e766c6f-672d-616e-6174-68656d613031")
            start, end = struct.unpack_from("<QQ", entries, 288)
            assert start * 512 == 205 << 20 and (end - start + 1) * 512 == 64 << 20
            f.seek(201 << 20)
            assert f.read(8) == b"sentinel"
            f.seek(start * 512 + 4096)
            stamp = struct.pack("<QII", 1, 4, zlib.crc32(b"boot"))
            f.write(stamp)
            f.seek(start * 512 + 8192)
            f.write(b"boot")
            f.seek(start * 512 + (32 << 20) - 4096)
            f.write(stamp)
        assert subprocess.check_output([reader, "recover-disk", image]) == b"boot"
        with image.open("r+b") as f:
            f.seek(512)
            f.write(b"broken")
        fallback = subprocess.run([reader, "recover-disk", image], capture_output=True, check=True)
        assert fallback.stdout == b"boot" and b"backup GPT" in fallback.stderr
        previous = b"xboot early v1 save 12\nreading kernel\n"
        previous += f"crc32 {zlib.crc32(previous):08x}\n".encode()
        (root / "early0.log").write_bytes(previous)
        (root / "early1.log").write_bytes(b"xboot early v1 save 13\ninterrupted")
        assert subprocess.check_output([reader, "recover-early", root]) == previous


if __name__ == "__main__":
    check(*sys.argv[1:])
