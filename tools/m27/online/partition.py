#!/usr/bin/env python3
"""Plan a USB-free Linux installation on one explicitly prepared, empty GPT partition."""
import argparse
from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
from uuid import UUID

import installer as online
from installer import MIB, SECTOR, require
import staged


APFS = "7C3457EF-0000-11AA-AA11-00306543ECAC"
ESP = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B"
SECURE_BOOT = Path("/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c")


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


def disk_name(target):
    match = re.fullmatch(r"/dev/(?:(sd[a-z]+)|(nvme\d+n\d+)p)[1-9]\d*", target)
    require(match, "Specify the partition itself, e.g. /dev/nvme0n1p4 or /dev/sda4")
    return match[1] or match[2]


def guid(value):
    require(value and re.fullmatch(r"[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}", value)
            and UUID(value).int, "Missing or invalid GPT identity")
    return value.upper()


def validate(disk, table, target, mount, generation):
    """Cross-check the kernel's partition extents against the on-disk GPT, including the ESP."""
    name = disk_name(target)
    require(disk["name"] == name and disk["type"] == "disk" and disk["pttype"] == "gpt"
            and disk["tran"] in ("ata", "sata", "nvme") and disk["log-sec"] == SECTOR
            and not (disk["rm"] or disk["ro"] or disk["hotplug"] or disk["fstype"])
            and (disk["serial"] or "").strip() and generation > 0,
            "Expected a fixed, writable internal GPT SATA or NVMe disk with 512-byte sectors")
    require(mount["fstype"] == "vfat" and mount["fsroot"] == "/" and "rw" in mount["options"].split(","),
            "The ESP must be a writable FAT32 mount")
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
        entries = [p for p in table["parts"] if online.partition(name, p["num"]) == part["name"]]
        require(len(entries) == 1 and part["type"] == "part" and not part["ro"], "Invalid partition")
        entry = entries[0]
        require((entry["type"], entry["uuid"], entry["start"], entry["size"] * SECTOR) ==
                (kind, guid(part["partuuid"]), part["start"], part["size"])
                and (part["parttype"] or "").upper() == kind, "GPT type, identity or extent mismatch")
        return part, entry

    children = disk.get("children") or []
    part, entry = checked([p for p in children if "/dev/" + p["name"] == target], APFS)
    efi, esp_entry = checked([p for p in children if p["maj:min"] == mount["maj:min"]], ESP)
    require(entry["name"] == "ANATHEMA" and part["partlabel"] == "ANATHEMA"
            and part["partflags"] in (None, "", "0x0") and part["maj:min"] != efi["maj:min"]
            and not (part["fstype"] or part["pttype"] or part.get("children") or any(part["mountpoints"])),
            "Expected an unused, unformatted APFS-type partition named ANATHEMA")
    require(online.ROOT_MIN <= part["size"] <= online.ROOT_MAX and not part["size"] % MIB
            and not (entry["start"] * SECTOR) % staged.BLOCK, "Expected an aligned, whole-MiB partition of 40 to 512 GiB")
    require(efi["fstype"] == "vfat" and efi["fsver"] == "FAT32" and mount["target"] in efi["mountpoints"],
            "Expected an existing mounted FAT32 EFI System Partition")
    return Plan(name, disk["serial"], guid(disk["ptuuid"]), generation, target, part["maj:min"],
                entry["uuid"], entry["start"], part["size"], Path(mount["target"]),
                efi["maj:min"], esp_entry["uuid"], mount["id"])


def device_id(number):
    return f"{os.major(number)}:{os.minor(number)}"


def plan(target, esp):
    name = disk_name(target)
    require(SECURE_BOOT.is_file() and SECURE_BOOT.read_bytes()[4:] == b"\0",
            "Cannot confirm UEFI with Secure Boot off")
    require(esp.is_absolute() and esp == esp.resolve(strict=True), "Specify the real ESP mount point")
    online.run("udevadm", "settle")
    fields = ("NAME,MAJ:MIN,TYPE,TRAN,SIZE,SERIAL,RM,RO,LOG-SEC,HOTPLUG,START,PTTYPE,PTUUID,"
              "PARTTYPE,PARTUUID,PARTLABEL,PARTFLAGS,FSTYPE,FSVER,MOUNTPOINTS")
    generation = online.sysfs(name, "diskseq")
    disks = json.loads(online.output("lsblk", "--bytes", "--json", "--output", fields, "/dev/" + name))["blockdevices"]
    mounts = json.loads(online.output("findmnt", "--json", "--mountpoint", esp, "--output",
                                      "ID,TARGET,MAJ:MIN,FSTYPE,FSROOT,OPTIONS"))["filesystems"]
    require(len(disks) == len(mounts) == 1 and mounts[0]["target"] == str(esp), "Ambiguous disk or EFI mount")
    result = validate(disks[0], online.gpt("/dev/" + name), target, mounts[0], generation)
    info = os.lstat(target)
    require(stat.S_ISBLK(info.st_mode) and device_id(info.st_rdev) == result.device
            and device_id(esp.stat().st_dev) == result.esp_device, "Device node or EFI mount changed")
    require(not online.holders(Path(target).name)
            and not online.output("wipefs", "--no-act", "--noheadings", "--output", "TYPE", target),
            "Partition busy or contains a disk signature")
    require(online.sysfs(name, "diskseq") == generation, "Disk changed while checking the partition")
    return result


def check_esp(esp, files):
    require((esp / "EFI").is_dir() and not (esp / "EFI").is_symlink(), "No EFI directory on the selected ESP")
    for directory in (esp, esp / "EFI"):
        require(not any(p.name.casefold() == "anathema" for p in directory.iterdir()),
                "Existing Anathema files on the ESP. Refusing to replace them.")
    if files:
        needed = 16 * MIB + sum(path.stat().st_size + 65536 for path in files.values())
        require(shutil.disk_usage(esp).free >= needed, f"EFI needs {needed} free bytes including headroom")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True, help="explicit partition device")
    parser.add_argument("--esp", type=Path, required=True, help="existing EFI mount on that disk")
    parser.add_argument("--stage", type=Path, help="output directory printed by stage.py")
    args = parser.parse_args()
    require(sys.platform == "linux" and os.geteuid() == 0, "Run the partition planner as root on Linux")
    selected = plan(args.target, args.esp)
    print(f"Target {selected.target}  {selected.guid}  {selected.size // MIB} MiB  disk {selected.serial}")
    print(f"Existing ESP {selected.esp}  {selected.esp_guid}")
    check_esp(selected.esp, {})
    if not args.stage:
        print(f"Plan only. Stage as a normal user with --size-mib {selected.size // MIB}.")
        return
    with staged.regular(args.stage / "apfs.img").open("rb") as src:
        _, files = staged.verify(args.stage, src, selected.size)
        check_esp(selected.esp, files)
        print("Verified. Plan only. No changes made.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.CalledProcessError) as error:
        sys.exit(f"Stopped. {error}")
