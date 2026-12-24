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
TWO_PLACES = b"anathema-xboot: loader at EFI/BOOT or EFI/Anathema\n"
RECEIPT = "partition.json"
MENU = "EFI/Anathema/menu.efi"
VISIBILITY = "EFI/Anathema/.contentVisibility"
SETTINGS = "anathema/start.cfg"


def is_loader(data):
    return data.startswith(b"MZ") and b"anathema-xboot: " in data and r"\anathema\xkernel".encode("utf-16-le") in data


def menu_program(path):
    require(regular(path).stat().st_size <= 4 << 20, "Oversized start menu")
    data = path.read_bytes()
    require(data.startswith(b"MZ") and b"anathema-start-menu 1" in data and not is_loader(data),
            "Invalid Anathema start menu")
    return data


def place_menu(out, program):
    tree = out / "esp"
    for name, data in (("menu.efi", menu_program(program)), (".contentVisibility", b"Disabled")):
        path = tree / name
        path.unlink(missing_ok=True)
        with path.open("xb") as dst:
            dst.write(data)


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


def same_superblock(a, b):
    # macOS writes block zero on its own when it unmounts, after the ring's copy
    # with the same transaction. In between only nx_counters (984 to 1240: how many
    # checksums it computed, "for debugging" in Apple's APFS reference) move on,
    # and the checksum with them. Everything that says what is on the volume is equal.
    return a[8:984] == b[8:984] and a[1240:] == b[1240:]


def checkpoint(src, size, fresh=False):
    # A booted volume may have advanced the ring. Block zero alone is never
    # enough to prove the current volume set before erasing a partition.
    first = block(src, 0, size)
    require(first[24:26] == b"\x01\0" and struct.unpack_from("<4sIQ", first, 32) == (b"NXSB", BLOCK, size // BLOCK)
            and any(first[72:88]), "Expected an exact-size APFS container")
    count, _, start = struct.unpack_from("<IIQ", first, 104)
    require(0 < count <= 4096 and 0 < start <= size // BLOCK - count, "Unsupported APFS checkpoint area")
    src.seek(start * BLOCK)
    latest, position = first, None
    newest, = struct.unpack_from("<Q", first, 16)
    maps = {}
    for index in range(count):
        data = src.read(BLOCK)
        require(len(data) == BLOCK, "Short APFS checkpoint")
        if not any(data):
            continue
        checked(data)
        if data[24:26] == b"\x0c\0":  # checkpoint map
            if data[32] & 1:  # CHECKPOINT_MAP_LAST
                maps[index] = struct.unpack_from("<Q", data, 16)[0]
            continue
        require(data[24:26] == b"\x01\0" and data[32:48] == first[32:48] and data[72:88] == first[72:88]
                and data[104:120] == first[104:120], "Inconsistent APFS checkpoint")
        current, = struct.unpack_from("<Q", data, 16)
        require(current != newest or same_superblock(data, latest), "Conflicting APFS checkpoints")
        if current >= newest:
            newest, latest, position = current, data, index
    begin, length = struct.unpack_from("<II", latest, 136)
    require(newest and begin < count and 2 <= length <= count and position == (begin + length - 1) % count,
            "Missing or misplaced APFS checkpoint")
    if fresh:
        require(first == latest, "Staged APFS checkpoint has advanced")
    # The final checkpoint map immediately precedes its superblock, even across wraparound.
    require(maps.get((position - 1) % count) == newest, "Missing APFS checkpoint map")
    return latest


def check_apfs(src, size, identity):
    """Fresh images have a single fixed-key object map leaf and two volume slots in use."""
    require(size > 0 and size % BLOCK == 0 and src.seek(0, 2) == size,
            "Image does not exactly fit partition")
    nx = checkpoint(src, size, fresh=True)
    slots, = struct.unpack_from("<I", nx, 180)
    require(2 <= slots <= 100 and not any(nx[200:984]), "Expected only system and Preboot APFS volumes")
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
        require(any(volume[240:256]) and (volume[240:256] == identity.bytes) == (index == 0),
                "APFS volume does not match boot UUID")
    src.seek(0)


def valid_arguments(tokens, identity):
    return ([t for t in tokens if t.lower().startswith("rd=")] == ["rd=uuid"]
            and [t.lower() for t in tokens if t.lower().startswith("boot-uuid=")] == [f"boot-uuid={identity}"])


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
    files[MENU] = tree / "menu.efi"
    menu_program(files[MENU])
    files[VISIBILITY] = regular(tree / ".contentVisibility")
    require(files[VISIBILITY].read_bytes() == b"Disabled", "Incorrect menu visibility")
    loader = files[LOADER].read_bytes()
    require(is_loader(loader) and TWO_PLACES in loader, "Unrecognized staged xboot")
    tokens = files["anathema/xargs.txt"].read_text().split()
    require(valid_arguments(tokens, identity), "EFI boot UUID mismatch")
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
    return {"version": 2, "bytes": size, "volume_uuid": str(identity), "sha256": digest, "boot": boot}, files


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
