"""Check the exact APFS and EFI output of anathema-core build --installed."""
import hashlib
import json
from pathlib import Path
import re
import struct
from uuid import UUID

from installer import require


BLOCK = 4096
SUPPORT = ("xargs.txt", "xkernel", "xkc.bin", "xcp.bin", "xcp2.bin", "xcp3.bin",
           "xmark.bin", "xpatch-amd")
LOADER = "EFI/Anathema/BOOTX64.EFI"
RECEIPT = "partition.json"


def regular(path):
    require(not path.is_symlink() and path.is_file() and path.stat().st_size,
            f"Missing, empty or redirected staged file: {path.name}")
    return path


def block(src, number, size):
    require(0 <= number < size // BLOCK, "APFS pointer outside the image")
    src.seek(number * BLOCK)
    data = src.read(BLOCK)
    require(len(data) == BLOCK, "Short APFS block")
    return checked(data)


def checked(data):
    require(data[:8] == checksum(data), "APFS checksum mismatch")
    return data


def checksum(data):
    mod = 0xffffffff
    a = total = 0
    for word, in struct.iter_unpack("<I", data[8:]):
        a = (a + word) % mod
        total = (total + a) % mod
    first = mod - (a + total) % mod
    second = mod - (a + first) % mod
    return struct.pack("<II", first, second)


def check_apfs(src, size, identity):
    """Fresh images have a single fixed-key object map leaf and two volume slots in use."""
    require(size > 0 and size % BLOCK == 0 and src.seek(0, 2) == size,
            "Image does not exactly fit partition")
    nx = block(src, 0, size)
    require(struct.unpack_from("<4sIQ", nx, 32) == (b"NXSB", BLOCK, size // BLOCK),
            "Invalid APFS container geometry")
    omap = block(src, struct.unpack_from("<Q", nx, 160)[0], size)
    leaf = block(src, struct.unpack_from("<Q", omap, 48)[0], size)
    flags, level, count, offset, table = struct.unpack_from("<HHIHH", leaf, 32)
    oids = struct.unpack_from("<QQ", nx, 184)
    require((flags, level, count, offset) == (7, 0, 2, 0) and 8 <= table <= BLOCK - 40 - 56 - 64
            and all(oids) and oids[0] != oids[1], "Expected the system and Preboot APFS volumes")
    for index, oid in enumerate(oids):
        # Keys start after the table. Values grow back from the 40-byte B-tree footer.
        key, value = struct.unpack_from("<HH", leaf, 56 + 4 * index)
        require((key, value) == (16 * index, 16 * (index + 1))
                and struct.unpack_from("<Q", leaf, 56 + table + key)[0] == oid,
                "Invalid APFS volume map")
        flags, length, address = struct.unpack_from("<IIQ", leaf, BLOCK - 40 - value)
        require(flags == 0 and length == BLOCK, "Invalid APFS object size or flags")
        volume = block(src, address, size)
        require(struct.unpack_from("<Q", volume, 8)[0] == oid
                and struct.unpack_from("<4sI", volume, 32) == (b"APSB", index)
                and struct.unpack_from("<H", volume, 964)[0] == (0, 0x10)[index],
                "Unexpected APFS volume identity or role")
        require((volume[240:256] == identity.bytes) == (index == 0),
                "APFS volume does not match boot UUID")
    src.seek(0)


def boot_files(out, identity):
    tree = out / "esp"
    for directory in (tree, tree / "anathema", tree / "EFI", tree / "EFI/BOOT"):
        require(directory.is_dir() and not directory.is_symlink(), "Missing or redirected boot directory")
    files = {f"anathema/{name}": regular(tree / "anathema" / name) for name in SUPPORT}
    # Omitting this optional file bypasses xboot's check for instructions used by this build.
    cpu = tree / "anathema/xcpu.txt"
    if cpu.exists() or cpu.is_symlink():
        files["anathema/xcpu.txt"] = regular(cpu)
    files[LOADER] = regular(tree / "EFI/BOOT/BOOTX64.EFI")
    tokens = files["anathema/xargs.txt"].read_text().split()
    require([t.lower() for t in tokens if t.lower().startswith("boot-uuid=")] == [f"boot-uuid={identity}"]
            and "rd=uuid" in tokens, "EFI boot UUID mismatch")
    return files


def sha256(path):
    with path.open("rb") as src:
        return hashlib.file_digest(src, "sha256").hexdigest()


def inspect(out, src, size):
    raw = regular(out / "volume-uuid").read_text().strip()
    require(re.fullmatch(r"[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}", raw),
            "Invalid volume UUID")
    identity = UUID(raw)
    require(identity.int, "Missing volume UUID")
    check_apfs(src, size, identity)
    files = boot_files(out, identity)
    boot = {name: sha256(path) for name, path in files.items()}
    digest = hashlib.file_digest(src, "sha256").hexdigest()
    src.seek(0)
    return {"version": 1, "bytes": size, "volume_uuid": str(identity), "sha256": digest, "boot": boot}, files


def verify(out, src, size):
    expected = json.loads(regular(out / RECEIPT).read_text())
    actual, files = inspect(out, src, size)
    require(actual == expected, "Image or boot files changed since staging")
    return actual, files


def finish(out: Path, size: int):
    # A partial or failed build must never carry a valid install receipt.
    with regular(out / "apfs.img").open("rb") as src:
        receipt, _ = inspect(out, src, size)
    with (out / RECEIPT).open("x") as dest:
        json.dump(receipt, dest, indent=2)
        dest.write("\n")
