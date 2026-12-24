#!/usr/bin/env python3
"""Install to one empty GPT partition or explicitly replace a verified Anathema system. Plans by default."""
import argparse
from contextlib import contextmanager, nullcontext
import ctypes
from dataclasses import dataclass, replace
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
from uuid import UUID

import gptcheck
import installer as online
from installer import MIB, SECTOR, require
import previous
import staged
import start
import unfinished


APFS = "7C3457EF-0000-11AA-AA11-00306543ECAC"
ESP = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B"
SECURE_BOOT = Path("/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c")
CHUNK = 4 * MIB


@dataclass(frozen=True)
class Plan:
    disk: str
    serial: str
    disk_uuid: str
    generation: int
    target: str
    device: str
    guid: str
    start: int
    size: int
    esp: Path
    esp_device: str
    esp_guid: str
    mount_id: int
    prior: previous.Evidence | None = None
    retry: unfinished.Record | None = None
    boot_state: tuple = ()
    table_proof: bytes = b""
    menu: start.Menu | None = None
    original_order: str | None = None
    model: str = ""
    label: str = ""

    def ident(self):
        return self.disk_uuid, self.guid, self.start, self.size


def disk_name(target):
    match = re.fullmatch(r"/dev/(?:(sd[a-z]+)|(nvme\d+n\d+)p)[1-9]\d*", target)
    require(match, "Specify the partition itself, e.g. /dev/nvme0n1p4 or /dev/sda4")
    return match[1] or match[2]


def guid(value):
    require(value and re.fullmatch(r"[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}", value)
            and UUID(value).int, "Missing or invalid GPT identity")
    return value.upper()


def validate(disk, table, target, mount, generation, reinstall=False):
    """Cross-check the kernel's partition extents against the on-disk GPT, including the ESP."""
    name = disk_name(target)
    require(disk["name"] == name and disk["type"] == "disk" and disk["pttype"] == "gpt"
            and disk["tran"] in ("ata", "sata", "nvme") and disk["log-sec"] == SECTOR
            and not (disk["rm"] or disk["ro"] or disk["hotplug"] or disk["fstype"])
            and (disk["serial"] or "").strip() and generation > 0,
            "Expected a fixed, writable internal GPT SATA or NVMe disk with 512-byte sectors")
    require(mount["fstype"] == "vfat" and mount["fsroot"] == "/" and "rw" in mount["options"].split(","),
            "The ESP must be a writable FAT32 mount")
    require(guid(table["id"]) == guid(disk["ptuuid"]), "GPT disk identity mismatch")
    children = disk.get("children") or []
    # A running OS may still have the old partition bounds after an on-disk edit.
    # Even if our target agrees, a mounted neighbor could still extend into it.
    entries = {online.partition(name, p["num"]): p for p in table["parts"]}
    require(len(entries) == len(table["parts"]) == len(children)
            and set(entries) == {p["name"] for p in children}, "Kernel and GPT partition lists disagree")
    for part in children:
        entry = entries[part["name"]]
        require(part["type"] == "part" and
                (entry["type"], entry["uuid"], entry["start"], entry["size"] * SECTOR) ==
                ((part["parttype"] or "").upper(), guid(part["partuuid"]), part["start"], part["size"]),
                "GPT type, identity or extent mismatch")
    cursor = table["first"]
    seen = set()
    for entry in table["parts"]:
        ident = guid(entry["uuid"])
        require(entry["start"] >= cursor and entry["size"] > 0 and ident not in seen,
                "Overlapping or ambiguous GPT entries")
        cursor = entry["start"] + entry["size"]
        seen.add(ident)
    require(cursor <= table["last"] + 1 <= disk["size"] // SECTOR, "GPT exceeds the disk")

    def checked(matches, kind):
        require(len(matches) == 1, "Target and ESP must be distinct partitions on this disk")
        part = matches[0]
        entry = entries[part["name"]]
        require(entry["type"] == kind and not part["ro"], "Wrong partition type or read-only device")
        return part, entry

    part, entry = checked([p for p in children if "/dev/" + p["name"] == target], APFS)
    efi, esp_entry = checked([p for p in children if p["maj:min"] == mount["maj:min"]], ESP)
    # lsblk can repeat the parent's PTTYPE and PTUUID on a blank partition.
    # wipefs checks the device itself for any nested table or filesystem.
    inherited = part["pttype"] == "gpt" and part.get("ptuuid") == disk["ptuuid"]
    require(not entry.get("attrs")
            and part["partflags"] in (None, "", "0x0") and part["maj:min"] != efi["maj:min"]
            and (not part["pttype"] or inherited)
            and not (part.get("children") or any(part["mountpoints"])),
            "Expected an unmounted APFS-type partition without flags, child devices or nested partitions")
    if reinstall:
        # Windows may leave the GPT name as 'Basic data partition'. Check APFS itself below.
        require(part["fstype"] in (None, "", "apfs"), "Expected an existing APFS partition")
    else:
        require(entry["name"] == "ANATHEMA" and part["partlabel"] == "ANATHEMA" and not part["fstype"],
                "Expected an unused, unformatted APFS-type partition named ANATHEMA. After an installation to it that "
                "was cut off, use --retry")
    require(online.ROOT_MIN <= part["size"] <= online.ROOT_MAX and not part["size"] % staged.BLOCK
            and not (entry["start"] * SECTOR) % staged.BLOCK, "Expected a 4 KiB-aligned partition of 40 to 512 GiB")
    require(efi["fstype"] == "vfat" and efi["fsver"] == "FAT32" and mount["target"] in efi["mountpoints"],
            "Expected an existing mounted FAT32 EFI System Partition")
    return Plan(name, disk["serial"], guid(disk["ptuuid"]), generation, target, part["maj:min"],
                entry["uuid"], entry["start"], part["size"], Path(mount["target"]),
                efi["maj:min"], esp_entry["uuid"], mount["id"],
                model=disk.get("model") or "", label=part.get("partlabel") or "")


def device_id(number):
    return f"{os.major(number)}:{os.minor(number)}"


def unique_disk(disk, attached):
    # A byte-for-byte clone has different hardware but the same GPT GUIDs.
    serial = (disk["serial"] or "").strip().casefold()
    require(serial, "The target drive has no serial number")
    disk_id = guid(disk["ptuuid"])
    others = [d for d in attached if d["name"] != disk["name"]]
    require(all((d.get("ptuuid") or "").upper() != disk_id for d in others),
            "Another attached drive has the same GPT disk ID. Disconnect the clone before installing.")
    require(all((d.get("serial") or "").strip().casefold() != serial for d in others),
            "The target serial number is not unique. Disconnect the other drive before installing.")


def plan(target, esp, reinstall=False, previous_args=None, retry=False, first=None):
    require(not (retry and reinstall), "--retry already knows what was replaced: leave --reinstall out")
    require(reinstall or previous_args is None, "--previous-args requires --reinstall")
    name = disk_name(target)
    require(SECURE_BOOT.is_file() and SECURE_BOOT.read_bytes()[4:] == b"\0",
            "Cannot confirm the firmware setup. Save any BitLocker recovery key, then boot in UEFI mode with Secure Boot off")
    require(esp.is_absolute() and esp == esp.resolve(strict=True), "Specify the real ESP mount point")
    online.run("udevadm", "settle")
    fields = ("NAME,MAJ:MIN,TYPE,TRAN,SIZE,MODEL,SERIAL,RM,RO,LOG-SEC,HOTPLUG,START,PTTYPE,PTUUID,"
              "PARTTYPE,PARTUUID,PARTLABEL,PARTFLAGS,FSTYPE,FSVER,MOUNTPOINTS")
    generation = online.sysfs(name, "diskseq")
    attached = json.loads(online.output("lsblk", "--bytes", "--json", "--output", fields))["blockdevices"]
    disks = [d for d in attached if d["name"] == name]
    mounts = json.loads(online.output("findmnt", "--json", "--mountpoint", esp, "--output",
                                      "ID,TARGET,MAJ:MIN,FSTYPE,FSROOT,OPTIONS"))["filesystems"]
    require(len(disks) == len(mounts) == 1 and mounts[0]["target"] == str(esp), "Ambiguous disk or EFI mount")
    unique_disk(disks[0], attached)
    table = online.gpt("/dev/" + name)
    result = validate(disks[0], table, target, mounts[0], generation, reinstall or retry)
    with open("/dev/" + name, "rb") as raw:
        proof = gptcheck.check(raw, disks[0]["size"] // SECTOR, table, (result.guid, result.esp_guid))
    result = replace(result, table_proof=proof)
    info = os.lstat(target)
    require(stat.S_ISBLK(info.st_mode) and device_id(info.st_rdev) == result.device
            and device_id(esp.stat().st_dev) == result.esp_device, "Device node or EFI mount changed")
    require(not online.holders(Path(target).name), "Partition busy")
    signatures = online.output("wipefs", "--no-act", "--noheadings", "--output", "TYPE", target).split()
    if not retry and signatures == ["apfs"]:
        with open(target, "rb", buffering=0) as probe:
            record = unfinished.find(esp, result.ident())
            require(not record or unfinished.first_block(probe) != record.block0,
                    "An installation to this partition was cut off. See --retry in docs/partition-install.md")
    require(not signatures or ((reinstall or retry) and signatures == ["apfs"]), "Unexpected disk signature")
    with open(target, "rb", buffering=0) as probe:
        check_open_target(probe, result)
        if retry:
            record = unfinished.find(esp, result.ident())
            require(record, "No unfinished installation to this partition is recorded on the ESP")
            check_started(probe, record)
            state = unfinished.boot_state(esp, record)
            require(any(value != "new" for _, value in state),
                    "Both boot folders are already published. Refusing to retry over a possibly used installation.")
            result = replace(result, retry=record, boot_state=state)
        elif reinstall:
            identity = previous.installed(probe, result.size)
            result = replace(result, prior=previous.evidence(esp, identity, previous_args))
        else:
            # Check both ends early. The exclusive writer still checks every byte.
            for offset in (0, result.size - MIB):
                probe.seek(offset)
                require(probe.read(MIB) == bytes(MIB), "Partition contains data or could not be read")
    saved = result.retry.settings if retry else result.prior.settings if reinstall else None
    if retry:
        require(saved, "This interrupted installation predates the start menu. Retry with its original installer.")
        first = start.parse_settings(saved.encode())[0]
    entry = next(part for part in table["parts"] if part["uuid"] == result.esp_guid)
    extent = f"{entry['num']}:{entry['start']}:{entry['size']}"
    menu = start.plan(esp, result.esp_guid, extent, first, saved)
    if retry:
        require(menu.settings == saved, "Retry must keep the recorded start menu")
    original = " ".join(f"{i:04X}" for i, in struct.iter_unpack("<H", menu.before["BootOrder"][4:]))
    if retry:
        original = result.retry.original_order
        require(original and re.fullmatch(r"[0-9A-F]{4}( [0-9A-F]{4})*", original), "Missing recorded boot order")
    elif result.prior and start.SAVED in dict(result.prior.files):
        original = (esp / start.SAVED).read_text("ascii")
    result = replace(result, menu=menu, original_order=original)
    check_esp(esp, {}, result)
    require(online.sysfs(name, "diskseq") == generation, "Disk changed while checking the partition")
    return result


def check_started(dst, record):
    # The first block is written and flushed before all others. Without it nothing of ours is on the partition.
    require(unfinished.first_block(dst) == record.block0,
            "The partition does not start with the image of the unfinished installation: nothing was written, or something "
            "else was since. Install without --retry, or follow the steps in docs/partition-install.md")


def check_esp(esp, files, selected=None):
    prior = selected.prior if selected else None
    require((esp / "EFI").is_dir() and not (esp / "EFI").is_symlink(), "No EFI directory on the selected ESP")
    if prior:
        require(previous.evidence(esp, prior.installation, prior.external) == prior, "Previous boot files changed")
    if selected and selected.retry:
        require(unfinished.boot_state(esp, selected.retry) == selected.boot_state, "Boot files on the ESP changed")
    elif not prior or prior.external is not None:
        for directory in (esp, esp / "EFI"):
            require(not any(p.name.casefold() == "anathema" for p in directory.iterdir()),
                    "Existing Anathema files on the ESP. Refusing to replace them.")
    if files:
        needed = 16 * MIB + sum((len(path) if isinstance(path, bytes) else path.stat().st_size) + 65536
                                     for path in files.values())
        free = shutil.disk_usage(esp).free
        if selected and selected.retry:
            free += unfinished.reclaimable(esp, selected.ident())
        require(free >= needed, f"EFI needs {needed} free bytes including headroom. "
                "Back up old Anathema archives off the ESP. Leave other boot files alone.")


def check_open_target(dst, selected):
    import fcntl

    fd = dst.fileno()
    info = os.fstat(fd)
    # BLKGETDISKSEQ and BLKGETSIZE64 on x86-64 Linux, from the open partition itself.
    seq = int.from_bytes(fcntl.ioctl(fd, 0x80081280, bytes(8)), "little")
    size = int.from_bytes(fcntl.ioctl(fd, 0x80081272, bytes(8)), "little")
    require(stat.S_ISBLK(info.st_mode) and device_id(info.st_rdev) == selected.device
            and seq == selected.generation and size == selected.size
            and online.sysfs(Path(selected.target).name, "start") == selected.start,
            "The open partition no longer matches the confirmed target")


@contextmanager
def exclusive(selected):
    import fcntl

    # O_EXCL rejects mounted or claimed block devices. Keep this handle through readback.
    fd = os.open(selected.target, os.O_RDWR | os.O_NOFOLLOW | os.O_EXCL)
    with os.fdopen(fd, "r+b", buffering=0) as dst:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        check_open_target(dst, selected)
        yield dst


def require_blank(dst, size):
    dst.seek(0)
    zero = bytes(CHUNK)
    for offset in range(0, size, CHUNK):
        n = min(CHUNK, size - offset)
        require(dst.read(n) == zero[:n], "Target is not completely zero-filled or could not be read")
    dst.seek(0)


def write_verified(src, dst, size, digest):
    import fcntl

    src.seek(0)
    dst.seek(0)
    for offset in range(0, size, CHUNK):
        n = min(CHUNK, size - offset)
        data = src.read(n)
        require(len(data) == n, "Short APFS image")
        require(dst.write(data) == n, "Short partition write")
        if not offset:
            os.fsync(dst.fileno())  # first of all the proof that the rest is ours (check_started)
    os.fsync(dst.fileno())
    fcntl.ioctl(dst.fileno(), 0x1261)  # BLKFLSBUF: discard cached blocks before readback
    dst.seek(0)
    check = hashlib.sha256()
    for offset in range(0, size, CHUNK):
        n = min(CHUNK, size - offset)
        data = dst.read(n)
        require(len(data) == n, "Short partition read")
        check.update(data)
    require(check.hexdigest() == digest, "Partition readback failed")


def copy_boot_files(files, hashes, tmp):
    for name, src in files.items():
        dst = tmp / name
        dst.parent.mkdir(parents=True, exist_ok=True)
        with dst.open("xb") as dest:
            if isinstance(src, bytes):
                dest.write(src)
            else:
                with staged.regular(src).open("rb") as source:
                    shutil.copyfileobj(source, dest)
            dest.flush()
            os.fsync(dest.fileno())
        require(staged.sha256(dst) == hashes[name], f"Boot file verification failed for {name}")


def verify_boot_copy(tmp, hashes):
    # Publication moves entire directories. A new xargs-try.txt, for example,
    # would take precedence over the verified xargs.txt on the next boot.
    actual = {}
    for name in ("anathema", "EFI/Anathema"):
        for path in (tmp / name).iterdir():
            key = f"{name}/{path.name}"
            require(key in hashes, "Unexpected file in the temporary boot directories")
            actual[key] = staged.sha256(staged.regular(path))
    require(actual == hashes, "Temporary boot files changed during the partition write")


def move_directory(src, fd, name):
    # rename() can silently replace an empty directory created while the image was being written.
    libc = ctypes.CDLL(None, use_errno=True)
    require(hasattr(libc, "renameat2") and hasattr(libc, "syncfs"), "This host lacks safe EFI directory operations")
    if libc.renameat2(-100, os.fsencode(src), fd, os.fsencode(name), 1):  # RENAME_NOREPLACE
        raise OSError(ctypes.get_errno(), f"Could not move EFI directory to {name}")
    # A failed flush is still a completed move. Put it back before the
    # caller rolls back earlier moves, without replacing a concurrent file.
    if libc.syncfs(fd):
        error = ctypes.get_errno()
        if libc.renameat2(fd, os.fsencode(name), -100, os.fsencode(src), 1) or libc.syncfs(fd):
            raise OSError(ctypes.get_errno(), f"Could not restore the EFI directory after moving to {name}")
        raise OSError(error, "Could not sync the ESP")


def publish(tmp, fd, archive=(), new=unfinished.DIRS):
    """`archive`: directories of the old system to move away. `new`: directories to publish, the loader's last."""
    esp = Path(f"/proc/self/fd/{fd}")
    undo = []
    try:
        if archive:
            backup = Path(tempfile.mkdtemp(prefix="anathema-previous-", dir=esp))
            (backup / "EFI").mkdir()
            print(f"Saving previous boot files under /{backup.name} on the ESP.")
            for name in archive:
                move_directory(esp / name, fd, backup.name + "/" + name)
                undo.append((backup / name, name))
        for name in new:
            move_directory(tmp / name, fd, name)
            undo.append((esp / name, tmp.name + "/" + name))
    except (Exception, KeyboardInterrupt):
        # Undo only successful moves and never overwrite an unexpected new entry.
        for src, name in reversed(undo):
            move_directory(src, fd, name)
        raise


def recheck(selected, when):
    prior = selected.prior
    require(plan(selected.target, selected.esp, prior is not None, prior.external if prior else None,
                 selected.retry is not None, start.parse_settings(selected.menu.settings.encode())[0]
                 if selected.menu else None) == selected,
            f"Target or ESP changed {when}")


def menu_files(selected, receipt, files):
    require(selected.menu and staged.MENU in files and staged.VISIBILITY in files, "Missing start menu")
    data = selected.menu.settings.encode("ascii")
    extra = {staged.SETTINGS: data, start.SAVED: selected.original_order.encode("ascii")}
    boot = {**receipt["boot"], **{k: hashlib.sha256(v).hexdigest() for k, v in extra.items()}}
    return {**receipt, "boot": boot}, {**files, **extra}


def install(selected, src, receipt, files):
    if selected.menu:
        receipt, files = menu_files(selected, receipt, files)
    print(f"Erasing {selected.target} {selected.label!r}, {selected.size / (1 << 30):.2f} GiB "
          f"on {selected.model!r}, serial {selected.serial!r}. Other partitions keep their data.")
    print("Anathema boot files and the listed UEFI changes will be applied.")
    print("Use a disposable test PC with backups. Anathema relaxes macOS security checks.")
    prior, retry = selected.prior, selected.retry
    if retry:
        require(unfinished.make(selected, src, receipt) == replace(retry, prior=None, prior_boot=()),
                "This is not the staged build of the unfinished installation. Use the same one, or follow the steps in "
                "docs/partition-install.md")
        print("The installation to this partition was cut off. This starts it again from the beginning.")
        phrase = f"RETRY {selected.target} {selected.guid}"
    elif prior:
        print("Reinstall erases the old system, accounts and data. Saving boot files cannot restore them.")
        phrase = f"REINSTALL {selected.target} {selected.guid} {prior.installation.volume}"
    else:
        phrase = f"ERASE {selected.target} {selected.guid}"
    require(input(f"Type {phrase} to install > ") == phrase, "Cancelled")
    recheck(selected, "after confirmation")
    with exclusive(selected) as dst:
        print("Rechecking the target and staged image...")
        if retry:
            check_started(dst, retry)
        elif not prior:
            require_blank(dst, selected.size)
        src.seek(0)
        require(hashlib.file_digest(src, "sha256").hexdigest() == receipt["sha256"],
                "Staged APFS image changed")
        fd = os.open(selected.esp, os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            # Keep all EFI operations on the same mount, even if the path is detached.
            require(device_id(os.fstat(fd).st_dev) == selected.esp_device, "ESP changed")
            esp = Path(f"/proc/self/fd/{fd}")
            unfinished.clean(esp, selected.ident(), void=retry is None)
            check_esp(esp, files, selected)
            if retry:
                unfinished.slim(esp, selected.ident())
            tmp = Path(tempfile.mkdtemp(prefix="ana-", dir=esp))
            started = False
            try:
                copy_boot_files(files, receipt["boot"], tmp)
                # Test no-replace rename and sync on this filesystem before committing.
                (tmp / "probe").mkdir()
                move_directory(tmp / "probe", fd, tmp.name + "/renamed")
                (tmp / "renamed").rmdir()
                recheck(selected, "before writing")
                check_open_target(dst, selected)
                if prior:
                    require(previous.installed(dst, selected.size) == prior.installation,
                            "Previous APFS installation changed before writing")
                verify_boot_copy(tmp, receipt["boot"])
                with start.arranged(selected.menu) if selected.menu else nullcontext():
                    unfinished.write(tmp, retry or unfinished.make(selected, src, receipt))
                    print("Writing and verifying the selected partition. Do not interrupt.")
                    started = True
                    try:
                        write_verified(src, dst, selected.size, receipt["sha256"])
                        check_open_target(dst, selected)
                        verify_boot_copy(tmp, receipt["boot"])
                        check_esp(esp, {}, selected)
                        if selected.menu:
                            start.verify(selected.menu.after)
                        if retry:
                            # Only what the cut left undone: a directory that is already the new one stays.
                            state = dict(selected.boot_state)
                            publish(tmp, fd, [d for d in reversed(unfinished.DIRS) if state[d] == "old"],
                                    [d for d in unfinished.DIRS if state[d] != "new"])
                        else:
                            publish(tmp, fd, tuple(reversed(unfinished.DIRS)) if prior and prior.external is None else ())
                    except (Exception, KeyboardInterrupt):
                        print("Writing started. The partition or EFI files may be incomplete. Keep the staged build and "
                              f"/{tmp.name} on the ESP, and look for the reason first. Then the same command with --retry "
                              "instead of --reinstall starts again.", file=sys.stderr)
                        raise
                shutil.rmtree(tmp)
                unfinished.clean(esp, selected.ident(), void=True)
            finally:
                if not started and tmp.exists():
                    shutil.rmtree(tmp)
        finally:
            os.close(fd)
    print(r"Verified. Anathema starts through \EFI\Anathema\menu.efi.")


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--target", required=True, help="explicit partition device")
    parser.add_argument("--esp", type=Path, required=True, help="existing EFI mount on that disk")
    parser.add_argument("--first", choices=("other", "macos"), help="start first, default other or previous choice")
    parser.add_argument("--stage", type=Path, help="output directory printed by stage.py")
    parser.add_argument("--reinstall", action="store_true", help="select an existing Anathema installation for erasure")
    parser.add_argument("--retry", action="store_true",
                        help="start an installation to this partition again that was cut off while writing")
    parser.add_argument("--previous-args", type=Path, help="old xargs.txt if the previous boot files are on a separate USB")
    parser.add_argument("--install", action="store_true", help="enable writing after typed confirmation")
    args = parser.parse_args()
    if args.install and not args.stage:
        parser.error("--install requires --stage")
    require(sys.platform == "linux" and os.geteuid() == 0, "Run the partition planner as root on Linux")
    os.umask(0o077)
    if args.retry and args.first:
        parser.error("--retry uses the start choice recorded before interruption")
    selected = plan(args.target, args.esp, args.reinstall, args.previous_args, args.retry, args.first)
    if selected.menu:
        selected.menu.describe()
    print(f"Target {selected.target} {selected.label!r}  {selected.guid}  {selected.size} bytes  "
          f"disk {selected.model!r} {selected.serial!r}")
    print(f"Existing ESP {selected.esp}  {selected.esp_guid}")
    if selected.prior:
        print(f"Reinstall would erase existing Anathema volume {selected.prior.installation.volume} and all its data.")
        if selected.prior.external is None:
            print("The two existing Anathema boot directories will be archived on this ESP.")
    if selected.retry:
        print(f"Unfinished installation of volume {selected.retry.volume_uuid}. The partition starts with it.")
        print("Boot files on the ESP: " + ", ".join(f"/{name} {what}" for name, what in selected.boot_state))
    if not args.stage:
        print(f"Plan only. Stage as a normal user with --size-bytes {selected.size}.")
        return
    with staged.regular(args.stage / "apfs.img").open("rb") as src:
        receipt, files = staged.verify(args.stage, src, selected.size)
        check_esp(selected.esp, menu_files(selected, receipt, files)[1] if selected.menu else files, selected)
        if args.install:
            install(selected, src, receipt, files)
        else:
            print("Verified staging files. Plan only. No changes made.")


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        sys.exit("Interrupted.")
    except (OSError, ValueError, KeyError, RuntimeError, EOFError, subprocess.CalledProcessError) as error:
        sys.exit(f"Stopped. {error}")
