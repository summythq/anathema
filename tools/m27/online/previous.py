"""Read an Anathema installation's APFS identity before an explicit destructive reinstall."""
from dataclasses import dataclass
import hashlib
from pathlib import Path
import re
import struct
from uuid import UUID

from installer import require
import staged
import start
from staged import BLOCK, LOADER, SUPPORT, block, checkpoint, regular, sha256, valid_arguments


# Even a loader-only boot leaves boot.log and kernel-prev.log. On native
# hardware xboot also records firmware tables in a separate, inert directory.
LOGS = {"xargs-tried.txt", "xkc-tried.bin", "boot.log", "boot-try.log", "drives.log", "early0.log", "early1.log",
        "early2.log", "kernel-prev.log", "update.log", "hwdump.txt", "report.txt", "usbmap.txt"}
FIRMWARE = "firmware-acpi"
DUMP = re.compile(r"(?:dsdt|ssdt-[0-9]+-[a-z0-9_-]{0,8})\.aml|variables\.txt")
# xboot main.rs tests these by presence. A zero-byte switch is intentional.
SWITCHES = {"watchdog", "xbootlog", "xpoweroff", "xhwdump", "xpatch-tsc", "xpat-wc", "xpatch-amd", "xpatch-spoof",
            "xamdflat", "xreport", "xnosmt", "xacpiforce", "xfwvars", "no-usb-map", "xnosleep", "no-usb-handoff"}
SETTINGS = {"xcpu.txt", "xwatchdog", "xwatchdog-try", "xskip", "xstop", "xigpu", "xgop", "xlogo.raw",
            "xargs-try.txt", "xkc-try.bin"}
# updater.rs swaps only payloads. Never recognize an arbitrary file by its suffix.
PAYLOADS = set(SUPPORT) | SWITCHES | SETTINGS
UPDATE = {"update-pending", "update-undo", "update-rolled-back"}
SUFFIXES = (".prev", ".new", ".prev-absent")


# The helper stages a signed driver or requested build for a later install.
# Archive only these exact shapes, never copy them into the new system.
BUNDLES = {"drivers", "wanted"}


def companion_file(folder, name):
    suffixes = (".new", ".prev") if folder == "drivers" else (".new",)
    base = next((name.removesuffix(s) for s in suffixes if name.endswith(s)), name)
    if base in {"manifest.json", "manifest.json.sig", "revoked.json", "revoked.json.sig"}:
        return True
    return folder == "drivers" and re.fullmatch(r"[a-z0-9_-][a-z0-9_.-]{0,54}\.kext\.tar", base)


def payload_name(name):
    return next((name.removesuffix(s) for s in SUFFIXES if name.endswith(s)), name)


def previous_file(path):
    name = path.name.lower()
    base = payload_name(name)
    absent = name.endswith(".prev-absent")
    if base in PAYLOADS and (absent or base in SWITCHES):
        require(not path.is_symlink() and path.is_file() and (not absent or not path.stat().st_size),
                f"Invalid switch or update marker: {name}")
        return path
    return regular(path)


def loader_hash(path):
    require(regular(path).stat().st_size <= 16 << 20, "Oversized previous EFI loader")
    data = path.read_bytes()
    # Match xboot update::is_ours for the active loader and every saved copy.
    require(staged.is_loader(data), "Unrecognized previous EFI loader")
    return hashlib.sha256(data).hexdigest()


@dataclass(frozen=True)
class Installation:
    volume: str
    fingerprint: str


@dataclass(frozen=True)
class Evidence:
    installation: Installation
    external: Path | None
    files: tuple
    settings: str | None = None


# The volumes behind M27: name, role, and who formatted it. The first start of macOS adds VM (swap) and the updater's
# Update to the container by itself. Any other volume was made by a person or another system, and stays.
OURS = (b"anathema apfs-mkimage", b"anathema-media apfs_write")
OTHERS = {(b"Preboot", 0x10): OURS, (b"VM", 0x8): (b"apfs_boot_util",), (b"Update", 0xc0): (b"com.apple.Mobi",)}


def known_volume(vol, index):
    name = vol[704:960].split(b"\0", 1)[0], struct.unpack_from("<H", vol, 964)[0]
    # Apple's tools add their version: "apfs_boot_util (3288.60.11)"
    by = vol[272:304].split(b"\0", 1)[0].split(b" (", 1)[0]
    if index == 0:
        return name == (b"M27", 0) and by in OURS
    return by in OTHERS.get(name, ())


def installed(src, size):
    """Only the original single M27 and the M27 + Preboot layouts are replaceable, with what macOS itself adds to them."""
    require(size > 0 and size % BLOCK == 0 and src.seek(0, 2) == size, "Wrong partition length")
    nx = checkpoint(src, size)
    xid, = struct.unpack_from("<Q", nx, 16)
    slots, = struct.unpack_from("<I", nx, 180)
    oids = struct.unpack_from("<100Q", nx, 184)
    count = oids.index(0) if 0 in oids else len(oids)
    require(xid and 1 <= count <= 1 + len(OTHERS) and count <= slots <= 100 and not any(oids[count:])
            and len(set(oids[:count])) == count,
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
    identities, names = [], set()
    for index, oid in enumerate(oids[:count]):
        require(oid in found, "Missing APFS volume")
        version, flags, length, address = found[oid]
        require(flags == 0 and length == BLOCK, "Unsupported APFS volume record")
        vol = block(src, address, size)
        require(struct.unpack_from("<QQ", vol, 8) == (oid, version)
                and struct.unpack_from("<H", vol, 24)[0] == 13 and struct.unpack_from("<4sI", vol, 32) == (b"APSB", index)
                and vol[264] & 1 and known_volume(vol, index) and vol[964:966] not in names,
                "Expected an unencrypted Anathema M27 installation")
        names.add(vol[964:966])
        identity = UUID(bytes=vol[240:256])
        require(identity.int and identity not in identities, "Invalid APFS volume UUID")
        identities.append(identity)
        digest.update(vol)
    src.seek(0)
    return Installation(str(identities[0]), digest.hexdigest())


def boot_arguments(path, identity):
    require(regular(path).stat().st_size <= 65536, "Oversized previous boot arguments")
    data = path.read_bytes()
    # esp::boot_uuid_of also understands a quoted UUID. Keep the one-root rule.
    tokens = [re.sub(r'^boot-uuid="([0-9a-fA-F-]{36})"$', r'boot-uuid=\1', t) for t in data.decode().split()]
    require(valid_arguments(tokens, identity.volume), "Previous boot UUID does not match this installation")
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
    files = {}
    for path in loader.parent.iterdir():
        name = path.name.lower()
        if name == "menu.efi":
            files[staged.MENU] = hashlib.sha256(staged.menu_program(path)).hexdigest()
            continue
        if name == ".contentvisibility":
            require(regular(path).read_bytes() == b"Disabled", "Unknown EFI visibility setting")
            files[staged.VISIBILITY] = sha256(path)
            continue
        suffix = name.removeprefix("bootx64.efi")
        require(name.startswith("bootx64.efi") and suffix in ("", ".prev", ".new") and LOADER + suffix not in files,
                "Unexpected files in the previous EFI loader directory")
        files[LOADER + suffix] = loader_hash(path)
    require(LOADER in files, "Missing previous EFI loader directory entry")
    settings = None
    for path in support.iterdir():
        name = path.name.lower()
        if name in ("wanted-build.txt", "wanted-build.txt.new"):
            require(regular(path).stat().st_size <= 11 and re.fullmatch(rb"[0-9]{1,3}[A-Z][0-9]{1,5}[a-z]?\n", path.read_bytes()),
                    "Unexpected requested macOS build")
            files["anathema/" + name] = sha256(path)
            continue
        if name in BUNDLES:
            require(path.is_dir() and not path.is_symlink() and path.stat().st_dev == esp.stat().st_dev,
                    "Invalid Companion directory")
            for item in path.iterdir():
                require(companion_file(name, item.name.lower()), f"Unexpected file in {name}: {item.name}")
                files[f"anathema/{name}/{item.name.lower()}"] = sha256(regular(item))
            continue
        if name == FIRMWARE:
            require(path.is_dir() and not path.is_symlink() and path.stat().st_dev == esp.stat().st_dev,
                    "Invalid firmware directory")
            for dump in path.iterdir():
                require(DUMP.fullmatch(dump.name.lower()),
                        "Unexpected file in previous firmware directory")
                files["anathema/firmware-acpi/" + dump.name.lower()] = sha256(regular(dump))
            continue
        if name == "boot-order-before.txt":
            require(regular(path).stat().st_size < 327680 and re.fullmatch(rb"[0-9A-F]{4}( [0-9A-F]{4})*", path.read_bytes()),
                    "Invalid previous boot order")
            files[start.SAVED] = sha256(path)
            continue
        if name == "start.cfg":
            require(regular(path).stat().st_size <= 2048, "Oversized start.cfg")
            data = path.read_bytes()
            start.parse_settings(data)
            settings = data.decode("ascii")
            files[staged.SETTINGS] = hashlib.sha256(data).hexdigest()
            continue
        base = payload_name(name)
        key = "anathema/" + name
        require(key not in files and (base in PAYLOADS or name in LOGS | UPDATE),
                f"Unexpected file in previous Anathema directory: {path.name}")
        if base in ("xargs.txt", "xargs-try.txt") and not name.endswith(".prev-absent"):
            files[key] = boot_arguments(path, identity)
        else:
            files[key] = sha256(previous_file(path))
    require("anathema/xargs.txt" in files, "Missing previous boot arguments")
    require("anathema/xkernel" in files and "anathema/xkc.bin" in files, "Missing previous kernel or collection")
    require((staged.MENU in files) == (staged.VISIBILITY in files) == (settings is not None),
            "Incomplete previous start menu")
    return Evidence(identity, None, tuple(sorted(files.items())), settings)
