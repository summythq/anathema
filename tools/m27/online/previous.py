"""Read an Anathema installation's APFS identity before an explicit destructive reinstall."""
from dataclasses import dataclass
import hashlib
from pathlib import Path
import re
import struct
from uuid import UUID

from installer import require
from staged import BLOCK, LOADER, SUPPORT, block, checked, regular, sha256


@dataclass(frozen=True)
class Installation:
    volume: str
    fingerprint: str


@dataclass(frozen=True)
class Evidence:
    installation: Installation
    external: Path | None
    files: tuple


def container(src, size):
    # macOS advances the checkpoint ring after the first boot. Block zero can be older.
    first = block(src, 0, size)
    require(first[24:26] == b"\x01\0" and struct.unpack_from("<4sIQ", first, 32) == (b"NXSB", BLOCK, size // BLOCK)
            and any(first[72:88]), "Expected an exact-size APFS container")
    count, _, start = struct.unpack_from("<IIQ", first, 104)
    require(0 < count <= 4096 and 0 < start <= size // BLOCK - count, "Unsupported APFS checkpoint area")
    src.seek(start * BLOCK)
    latest = first
    for _ in range(count):
        data = src.read(BLOCK)
        require(len(data) == BLOCK, "Short APFS checkpoint")
        if data[32:36] != b"NXSB" and data[24:26] != b"\x01\0":
            continue
        # Fail closed on a damaged checkpoint rather than identify a disk by stale metadata.
        require(checked(data)[32:48] == first[32:48] and data[72:88] == first[72:88]
                and data[24:26] == b"\x01\0", "Inconsistent APFS checkpoint")
        current, = struct.unpack_from("<Q", data, 16)
        newest, = struct.unpack_from("<Q", latest, 16)
        require(current != newest or data == latest, "Conflicting APFS checkpoints")
        if current > newest:
            latest = data
    return latest


def installed(src, size):
    """Only the original single M27 and the M27 + Preboot layouts are replaceable."""
    require(size > 0 and size % BLOCK == 0 and src.seek(0, 2) == size, "Wrong partition length")
    nx = container(src, size)
    xid, = struct.unpack_from("<Q", nx, 16)
    slots, = struct.unpack_from("<I", nx, 180)
    oids = struct.unpack_from("<100Q", nx, 184)
    count = 2 if oids[1] else 1
    require(xid and count <= slots <= 100 and oids[0] and oids[0] != oids[1] and not any(oids[2:]),
            "Unexpected APFS volume set")
    map_at, = struct.unpack_from("<Q", nx, 160)
    omap = block(src, map_at, size)
    leaf_at, = struct.unpack_from("<Q", omap, 48)
    leaf = block(src, leaf_at, size)
    require(struct.unpack_from("<Q", omap, 8)[0] == map_at and struct.unpack_from("<H", omap, 24)[0] == 11
            and struct.unpack_from("<Q", leaf, 8)[0] == leaf_at
            and struct.unpack_from("<II", leaf, 24) == (0x40000002, 11), "Invalid APFS object map")
    flags, level, rows, offset, table = struct.unpack_from("<HHIHH", leaf, 32)
    require((flags, level, offset) == (7, 0, 0) and count <= rows <= 112
            and 4 * rows <= table <= BLOCK - 40 - 56 - 32 * rows, "Unsupported APFS volume map")
    found = {}
    for index in range(rows):
        # A checkpoint may retain several versions of an object. Resolve the newest
        # version at or before this checkpoint, using the fixed-size leaf's offsets.
        key, value = struct.unpack_from("<HH", leaf, 56 + index * 4)
        k, v = 56 + table + key, BLOCK - 40 - value
        require(k + 16 <= v and value >= 16, "Invalid APFS object offsets")
        oid, version = struct.unpack_from("<QQ", leaf, k)
        if oid in oids[:count] and 0 < version <= xid:
            require(oid not in found or found[oid][0] < version, "Ambiguous APFS volume version")
            found[oid] = (version, *struct.unpack_from("<IIQ", leaf, v))
    digest = hashlib.sha256(nx)
    identities = []
    for index, oid in enumerate(oids[:count]):
        require(oid in found, "Missing APFS volume")
        version, flags, length, address = found[oid]
        require(flags == 0 and length == BLOCK, "Unsupported APFS volume record")
        vol = block(src, address, size)
        require(struct.unpack_from("<QQ", vol, 8) == (oid, version)
                and struct.unpack_from("<H", vol, 24)[0] == 13 and struct.unpack_from("<4sI", vol, 32) == (b"APSB", index)
                and struct.unpack_from("<H", vol, 964)[0] == (0, 0x10)[index]
                and vol[264] & 1 and vol[704:960].split(b"\0", 1)[0] == (b"M27", b"Preboot")[index]
                and vol[272:304].split(b"\0", 1)[0] in (b"anathema apfs-mkimage", b"anathema-media apfs_write"),
                "Expected an unencrypted Anathema M27 installation")
        identity = UUID(bytes=vol[240:256])
        require(identity.int and identity not in identities, "Invalid APFS volume UUID")
        identities.append(identity)
        digest.update(vol)
    src.seek(0)
    return Installation(str(identities[0]), digest.hexdigest())


def boot_arguments(path, identity):
    require(regular(path).stat().st_size <= 65536, "Oversized previous boot arguments")
    data = path.read_bytes()
    tokens = data.decode().split()
    require([t for t in tokens if t.lower().startswith("rd=")] == ["rd=uuid"]
            and [t.lower() for t in tokens if t.lower().startswith("boot-uuid=")]
            == ["boot-uuid=" + identity.volume], "Previous boot UUID does not match this installation")
    return hashlib.sha256(data).hexdigest()


def evidence(esp, identity, external):
    if external is not None:
        # The previous USB or staging directory is evidence only. Never publish to it.
        return Evidence(identity, external, (("xargs.txt", boot_arguments(external, identity)),))
    support = esp / "anathema"
    loader = esp / LOADER
    for directory in (support, esp / "EFI", loader.parent):
        require(directory.is_dir() and not directory.is_symlink() and directory.stat().st_dev == esp.stat().st_dev,
                "Missing previous Anathema boot directories. For a separate USB, provide --previous-args")
    require([p.name.lower() for p in loader.parent.iterdir()] == ["bootx64.efi"],
            "Unexpected files in the previous EFI loader directory")
    require(regular(loader).stat().st_size <= 16 << 20, "Oversized previous EFI loader")
    data = loader.read_bytes()
    require(data.startswith(b"MZ") and b"anathema-xboot" in data, "Unrecognized previous EFI loader")
    files = {LOADER: hashlib.sha256(data).hexdigest(),
             "anathema/xargs.txt": boot_arguments(support / "xargs.txt", identity)}
    # Even a loader-only boot leaves boot.log and kernel-prev.log. On native
    # hardware xboot also records firmware tables in a separate, inert directory.
    known = set(SUPPORT) | {"xcpu.txt", "xargs-tried.txt", "xkc-tried.bin", "boot.log", "boot-try.log",
                            "drives.log", "early0.log", "early1.log", "early2.log", "kernel-prev.log",
                            "update.log", "hwdump.txt", "report.txt", "usbmap.txt"}
    for path in support.iterdir():
        name = path.name.lower()
        if name == "firmware-acpi":
            require(path.is_dir() and not path.is_symlink() and path.stat().st_dev == esp.stat().st_dev,
                    "Invalid firmware directory")
            for dump in path.iterdir():
                require(re.fullmatch(r"(?:dsdt|ssdt-[0-9]+-[a-z0-9_-]{0,8})\.aml|variables\.txt", dump.name.lower()),
                        "Unexpected file in previous firmware directory")
                files["anathema/firmware-acpi/" + dump.name.lower()] = sha256(regular(dump))
            continue
        require(name in known, f"Unexpected file in previous Anathema directory: {path.name}")
        if name != "xargs.txt":
            files["anathema/" + name] = sha256(regular(path))
    require("anathema/xkernel" in files and "anathema/xkc.bin" in files, "Missing previous kernel or collection")
    return Evidence(identity, None, tuple(sorted(files.items())))
