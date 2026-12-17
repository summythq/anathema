#!/usr/bin/env python3
"""Interactive Linux console for installing 27.3 onto one empty, dedicated drive."""
import getpass
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess as sp
import sys
import tempfile
import warnings

HERE = Path(__file__).resolve().parent
ASSETS = HERE / "assets"
CORE = HERE / "anathema-core"
GIB = 1 << 30
MIB = 1 << 20
ESP = 200 * MIB
ROOT = 64 * GIB
MIN_DISK = ROOT + 156 * GIB
WORK = Path("/run/anathema")
MAPPER = "/dev/mapper/ana-build"


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def run(*cmd, **kw):
    return sp.run(cmd, check=True, **kw)


def output(*cmd):
    return sp.check_output(cmd, text=True).strip()


def check_assets(live=True):
    tools = ("clang-19", "less")
    if live:
        tools += ("nmcli", "sgdisk", "mkfs.fat", "mcopy", "mkfs.ext4",
                  "cryptsetup", "wipefs", "lsblk", "udevadm", "curl")
    for tool in tools:
        require(shutil.which(tool), f"Missing {tool}")
    for tool in (CORE, ASSETS / "m27aot"):
        require(os.access(tool, os.X_OK), f"Missing executable {tool.name}")
    for name in ("BOOTX64.EFI", "AnathemaACPIPlatform.kext/Contents/MacOS/AnathemaACPIPlatform",
                 "AnathemaAccel.kext/Contents/MacOS/AnathemaAccel"):
        require((ASSETS / name).stat().st_size, f"Missing {name}")
    rt = ASSETS / "rt"
    lines = (rt / "rt.manifest").read_text().splitlines()
    require(lines[:3] == ["format 1", "built macos-sdk",
                         "commit 8b13168b541ddfb2ff9c352060b411e0fc1ab288"], "Unexpected runtime")
    for name in ("aot_rt.c.o", "aot_abi.c.o", "aot_x86.s.o", "aot_cxx.cpp.o", "rt.stamp"):
        digest = hashlib.sha256((rt / name).read_bytes()).hexdigest()
        require(f"sha256 {digest} {name}" in lines, f"Bad runtime file {name}")


def engine(*args, password=None, preview=False):
    # Consume the core's JSON stream. Never put account credentials on the command line.
    license_text = None
    building = args[0] == "build"
    in_root = built = False
    with sp.Popen([CORE, *args], text=True, stdout=sp.PIPE, stdin=sp.PIPE) as p:
        if password is not None:
            p.stdin.write(password + "\n")
        p.stdin.close()
        for line in p.stdout:
            # PR 134's rootapply mixes plain diagnostics with the core's events.
            # Keep draining stdout, but don't echo paths or account details.
            if in_root and not line.lstrip().startswith(("{", "[")):
                continue
            try:
                event = json.loads(line)
            except json.JSONDecodeError:
                raise RuntimeError(f"Invalid engine event during {args[0]}") from None
            require(isinstance(event, dict) and isinstance(event.get("event"), str),
                    "Expected an engine event object")
            kind = event["event"]
            if kind == "license":
                license_text = event["text"]
                if preview:
                    require(hashlib.sha256(license_text.encode()).hexdigest() == event["sha256"],
                            "License digest mismatch")
            elif kind == "log" and preview and event["text"].startswith("Apple product "):
                print(event["text"])
            elif kind == "check":
                print(event["name"], event["status"], event["detail"])
            elif kind == "progress":
                print(f"\r{event['done']:,} / {event['total']:,} {event['unit']}   ", end="", flush=True)
            elif kind == "step":
                in_root = building and event.get("id") == "root"
                print("\n" + event["title"])
            elif kind == "built":
                in_root = False
                built = True
            elif kind in ("error", "warn") and not (preview and event.get("code") == "license"):
                print("\n", event["text"], event.get("hint", ""))
        code = p.wait()
    require(code == (3 if preview else 0), f"Engine stopped during {args[0]} (exit {code})")
    require(not building or built, "Engine exited without confirming the build")
    if preview:
        require(license_text and license_text.strip(), "No Apple license returned")
    return license_text


def eligible(d):
    # A stick or an existing OS/data disk must never be a candidate.
    return (d["type"] == "disk" and d["tran"] in ("nvme", "sata", "ata")
            and not d["rm"] and not d["ro"] and d["log-sec"] == 512
            and d["size"] >= MIN_DISK and not d.get("children")
            and not any(d["mountpoints"]) and not d["fstype"] and not d["pttype"]
            and bool((d["serial"] or "").strip()) and not d["hotplug"]
            and re.fullmatch(r"(sd[a-z]+|nvme\d+n\d+)", d["name"]) is not None)


def disks():
    run("udevadm", "settle")
    fields = "NAME,TYPE,TRAN,SIZE,MODEL,SERIAL,RM,RO,LOG-SEC,MOUNTPOINTS,FSTYPE,PTTYPE,HOTPLUG"
    return json.loads(output("lsblk", "--bytes", "--json", "--output", fields))["blockdevices"]


def blank(d):
    path = "/dev/" + d["name"]
    require(not output("wipefs", "--no-act", "--noheadings", "--output", "TYPE", path),
            "Disk signatures present")
    require(not any((Path("/sys/class/block") / d["name"] / "holders").iterdir()), "Disk busy")
    return path


def generation(d):
    return (Path("/sys/class/block") / d["name"] / "diskseq").read_text().strip()


def confirm_drive(d, seq):
    require(generation(d) == seq, "Drive was removed or replaced")


def select_disk():
    candidates = [d for d in disks() if eligible(d)]
    for d in candidates:
        print(f"  {d['name']}   {d['model']}   {d['size'] // GIB} GiB   serial ending {d['serial'][-6:]}")
    require(candidates, "No empty, non-removable SATA/NVMe drive of at least 220 GiB with 512-byte sectors.")
    choice = input("Destination name (Enter cancels) > ").strip()
    matches = [d for d in candidates if d["name"] == choice]
    require(len(matches) == 1, "No destination selected")
    blank(matches[0])
    return matches[0]


def partition(path, n):
    return path + ("p" if path[-1].isdigit() else "") + str(n)


def prepare(d, seq):
    require(d in disks() and eligible(d), "Drive changed, cancelled")
    path = blank(d)
    confirm_drive(d, seq)
    # Reserve the final partitions before building. Keep them unbootable until verification.
    run("sgdisk", "-o", "-n", "1:2048:+200M", "-t", "1:8300",
        "-n", "2:0:+64G", "-t", "2:8300", "-n", "3:0:0", "-t", "3:8309", path)
    run("udevadm", "settle")
    parts = [partition(path, i) for i in (1, 2, 3)]
    for dev, expected in zip(parts, (ESP, ROOT, None)):
        require(output("lsblk", "-ndo", "PKNAME", dev) == d["name"], "Unexpected partition parent")
        length = int(output("blockdev", "--getsize64", dev))
        require(length == expected if expected else length >= 150 * GIB, "Unexpected partition size")
    return parts


def copy_verified(image, device, size):
    require(image.stat().st_size == size, "Unexpected image size")
    require(int(output("blockdev", "--getsize64", device)) == size, "Partition size changed")
    with image.open("rb") as src, open(device, "r+b", buffering=0) as dst:
        want = hashlib.sha256()
        while data := src.read(4 * MIB):
            want.update(data)
            require(dst.write(data) == len(data), "Short write")
        os.fsync(dst.fileno())
    run("blockdev", "--flushbufs", device)
    with open(device, "rb") as src:
        require(hashlib.file_digest(src, "sha256").digest() == want.digest(), "Read-back failed")


def populate(efi, apfs, out, disk, seq):
    uuid = (out / "volume-uuid").read_text().strip()
    tree = out / "esp"
    args = (tree / "anathema/xargs.txt").read_text().split()
    require(re.fullmatch(r"[0-9A-Fa-f]{8}(-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}", uuid)
            and "boot-uuid=" + uuid in args, "Root UUID mismatch")
    for f in ("EFI/BOOT/BOOTX64.EFI", "anathema/xkernel", "anathema/xkc.bin"):
        require((tree / f).stat().st_size, "Incomplete ESP")
    fat = out / "esp.img"
    with fat.open("xb") as f:
        f.truncate(ESP)
    run("mkfs.fat", "-F", "32", "-h", "2048", "-n", "ESP", fat)
    run("mcopy", "-s", "-i", fat, tree / "EFI", tree / "anathema", "::/")
    print("Writing and verifying APFS and EFI. Do not interrupt.")
    confirm_drive(disk, seq)
    copy_verified(out / "apfs.img", apfs, ROOT)
    confirm_drive(disk, seq)
    copy_verified(fat, efi, ESP)


def review(terms):
    print("This experimental system relaxes macOS security checks. Use a disposable PC.")
    run("less", "-E", "-", input=terms, text=True, env=dict(os.environ, LESSSECURE="1"))
    require(input("Type AGREE to accept Apple's displayed license > ") == "AGREE", "License declined")
    with warnings.catch_warnings():
        warnings.simplefilter("error", getpass.GetPassWarning)
        password = getpass.getpass("New password for the anathema account > ")
        require(len(password) >= 4 and password.isprintable(), "Use at least four printable characters")
        require(password == getpass.getpass("Repeat password > "), "Passwords did not match")
    return password


def build(cache, out, size, terms, password, *, jobs=2):
    digest = hashlib.sha256(terms.encode()).hexdigest()
    seen = engine("fetch", "--cache", cache, "--accept-license", "--license-sha256", digest)
    require(seen == terms, "License changed. Installation stopped.")
    engine("build", "--cache", cache, "--out", out, "--assets", ASSETS,
           "--size", str(size), "--aot", "all", "--jobs", str(jobs), "--password-stdin",
           password=password)


def install():
    check_assets()
    require(Path("/run/live/medium/live/filesystem.squashfs").is_file(), "Start from the installer USB")
    require(not Path(MAPPER).exists() and not WORK.is_mount(), "Workspace already in use")
    disk = select_disk()
    seq = generation(disk)
    print("The selected drive will be erased. A failed installation can leave an incomplete partition table.")
    with tempfile.TemporaryDirectory(dir="/run") as tmp:
        terms = engine("fetch", "--cache", tmp, preview=True)
    password = review(terms)
    phrase = f"ERASE {disk['name']} {disk['serial'][-6:]}"
    print(f"Erase {disk['model']} ({disk['size'] // GIB} GiB), including all data.")
    require(input(f"Type {phrase} to begin > ") == phrase, "Cancelled")
    efi, apfs, scratch = prepare(disk, seq)
    WORK.mkdir(mode=0o700, exist_ok=True)
    run("cryptsetup", "open", "--type", "plain", "--cipher", "aes-xts-plain64",
        "--key-size", "512", "--key-file", "-", scratch, "ana-build", input=os.urandom(64))
    try:
        run("mkfs.ext4", "-q", "-m", "0", "-E", "nodiscard", MAPPER)
        run("mount", "-o", "nodev,nosuid", MAPPER, WORK)
        try:
            os.environ["TMPDIR"] = str(WORK)
            cache, out = WORK / "cache", WORK / "out"
            build(cache, out, ROOT, terms, password)
            populate(efi, apfs, out, disk, seq)
        finally:
            os.environ.pop("TMPDIR", None)
            run("umount", WORK)
    finally:
        run("cryptsetup", "close", "ana-build")
    confirm_drive(disk, seq)
    run("sgdisk", "-d", "3", "-t", "2:af0a", "-t", "1:ef00", "/dev/" + disk["name"])
    run("sync")
    print("Verified. Shut down, remove the USB and select the new UEFI disk.")


def main():
    check_assets()
    print("\nAnathema 27.3 (26C5056a) | Online installer\n")
    print("A dedicated empty SSD is required. Nothing is written until you confirm erasure.")
    while True:
        try:
            print("\n1  Hardware check     2  Configure network     3  Test HTTPS")
            print("4  Install on blank SSD    5  Check Apple package    0  Power off")
            choice = input("Choose > ").strip()
            if choice == "1":
                engine("check")
            elif choice == "2":
                run("nmtui")
            elif choice == "3":
                run("nmcli", "device", "status")
                run("curl", "--fail", "--silent", "--show-error", "--max-time", "25",
                    "--output", "/dev/null", "https://www.apple.com/")
                print("Apple HTTPS reachable")
            elif choice == "4":
                install()
            elif choice == "5":
                with tempfile.TemporaryDirectory(dir="/run") as tmp:
                    engine("fetch", "--cache", tmp, preview=True)
                print("27.3 package found. License not accepted. Full download not started.")
            elif choice == "0":
                run("systemctl", "poweroff")
                return
        except (OSError, ValueError, RuntimeError, sp.CalledProcessError, getpass.GetPassWarning, KeyboardInterrupt) as err:
            print("\nStopped.", err)


if __name__ == "__main__":
    if sys.argv[1:] == ["--check-assets"]:
        check_assets()
    else:
        main()
