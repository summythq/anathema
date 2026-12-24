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
import threading
import time
import warnings

HERE = Path(__file__).resolve().parent
ASSETS = HERE / "assets"
CORE = HERE / "anathema-core"
# The graphical installer's own code (tools/m27/gui/installer): drives, other systems, boot files and boot entries.
BOOT = HERE / "anathema-boot"
MENU = Path("/usr/share/anathema/start-menu.efi")
GIB = 1 << 30
MIB = 1 << 20
ESP = 200 * MIB
# The system container is as large as the disk allows, between these. The build (download, extracted
# installer, translated programs, the image itself) lives in an encrypted partition behind it, which
# is deleted at the end; that space stays unallocated.
# The installed system measured 26.7 GB (24.9 GiB) at the end of the build. The floor adds about 15 GB of working
# room: swap files, logs, caches and Spotlight took 2.3 GB in a 3 h session and swap failed at 255 MiB free.
ROOT_MIN = 40 * GIB
ROOT_DEFAULT = 64 * GIB
ROOT_MAX = 512 * GIB
# The build area. With the engine writing the volume straight onto its partition (build --target) the high-water mark of
# a full install is 52.3 GiB (destinal's stat of out + cache + the compression spill; the installer's own sampling saw
# 45.9 GiB in a full run on a 130 GiB virtual disk). 60 GiB keeps about 15% above that. Every install logs its own
# "peak scratch" so this can be checked against real runs.
SCRATCH = 60 * GIB
MIN_DISK = ESP + ROOT_MIN + SCRATCH + 2 * GIB
# the names anathema-boot closes and reads again when it finishes a drive
WORK = Path("/run/anathema/work")
MAPPER = "/dev/mapper/anathema-build"
BOOT_DISK = Path("/run/anathema/boot-disk")
CLANG = "/usr/bin/clang-19"
LOG = Path("/run/anathema-install.log")


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def run(*cmd, **kw):
    return sp.run(cmd, check=True, **kw)


def output(*cmd):
    return sp.check_output(cmd, text=True).strip()


def check_assets():
    for tool in ("clang-19", "nmcli", "nmtui", "sgdisk", "mkfs.fat", "mcopy", "mkfs.ext4",
                 "cryptsetup", "wipefs", "lsblk", "udevadm", "less", "curl", "nm-online"):
        require(shutil.which(tool), f"Missing {tool}")
    for tool in (CORE, BOOT, ASSETS / "m27aot"):
        require(os.access(tool, os.X_OK), f"Missing executable {tool.name}")
    for name in ("BOOTX64.EFI", "AnathemaACPIPlatform.kext/Contents/MacOS/AnathemaACPIPlatform",
                 "AnathemaAccel.kext/Contents/MacOS/AnathemaAccel"):
        require((ASSETS / name).stat().st_size, f"Missing {name}")
    require((ASSETS / "rt" / "rt.manifest").is_file(), "Missing the runtime manifest")
    require(MENU.is_file() and MENU.stat().st_size, "Missing the start menu")


T0 = time.monotonic()
PEAK = {"used_mib": 0, "scratch_gib": 0.0}


def log(text):
    try:
        with LOG.open("a") as f:
            f.write(text if text.endswith("\n") or not text else text + "\n")
    except OSError:
        pass


def note(text):
    """One line on the console and in the install log, with the time since the installer started."""
    line = f"[{time.monotonic() - T0:7.1f}s] {text}"
    print(line, flush=True)
    try:
        with LOG.open("a") as f:
            f.write(line + "\n")
    except OSError:
        pass


def watch_memory():
    """Remember the most RAM in use (MemTotal - MemAvailable) while the installer runs."""
    def loop():
        while True:
            try:
                m = {l.split(":")[0]: int(l.split()[1]) for l in open("/proc/meminfo")}
                PEAK["used_mib"] = max(PEAK["used_mib"], (m["MemTotal"] - m["MemAvailable"]) // 1024)
            except (OSError, ValueError, KeyError):
                pass
            time.sleep(2)
    threading.Thread(target=loop, daemon=True).start()


def watch_scratch():
    """Remember the most of the build area in use (the scratch peak that sets the smallest usable drive)."""
    def loop():
        while WORK.is_mount():
            try:
                u = shutil.disk_usage(WORK)
                PEAK["scratch_gib"] = max(PEAK["scratch_gib"], (u.total - u.free) / GIB)
            except OSError:
                pass
            time.sleep(5)
    threading.Thread(target=loop, daemon=True).start()


def external_devices(listing):
    """Ethernet devices NetworkManager only sees as 'connected (externally)', from `nmcli -t -f DEVICE,TYPE,STATE`.
    A NIC the initramfs configured (netboot) comes up like that without DNS."""
    return [dev for dev, kind, state in (line.split(":", 2) for line in listing.splitlines() if line.count(":") >= 2)
            if kind == "ethernet" and "externally" in state]


def reactivate_ethernet():
    try:
        for dev in external_devices(output("nmcli", "-t", "-f", "DEVICE,TYPE,STATE", "device")):
            sp.run(["nmcli", "device", "disconnect", dev], stdout=sp.DEVNULL, stderr=sp.DEVNULL)
            sp.run(["nmcli", "device", "connect", dev], stdout=sp.DEVNULL, stderr=sp.DEVNULL)
    except (OSError, sp.CalledProcessError):
        pass


def wait_online(seconds=60):
    """DHCP and Wi-Fi association take a few seconds after the link comes up."""
    reactivate_ethernet()
    if sp.run(["nm-online", "--quiet", "--timeout", str(seconds)]).returncode:
        print("No network connection yet. Use option 2 to connect (Wi-Fi asks for its password there).")


ZONEINFO = Path("/usr/share/zoneinfo")


def time_zones(table=ZONEINFO / "zone.tab"):
    return [l.split("\t")[2].strip() for l in table.read_text().splitlines() if l and not l.startswith("#")]


def find_zone(typed, zones):
    """The zone meant by "europe/berlin", "Berlin" or "new york"; None when nothing or several fit."""
    want = "_".join(typed.split()).lower()
    for names in ({z.lower(): z for z in zones}, {z.rsplit("/", 1)[-1].lower(): z for z in zones}):
        if want in names:
            return names[want]
    return None


def ask_time_zone(zones=None, local=Path("/etc/localtime")):
    """Which time zone macOS gets. Its Setup Assistant never asks. Offers this computer's when it has one."""
    zones = zones or time_zones()
    here = os.path.realpath(local).partition("zoneinfo/")[2]
    here = here if here in zones else ""
    while True:
        typed = input("Time zone for macOS, such as Europe/Berlin or Chicago" + (f" [{here}]" if here else "") + " > ").strip()
        zone = find_zone(typed, zones) if typed else here
        if zone:
            return zone
        print("No time zone of that name. Type the nearest big city, or Continent/City.")


def engine(*args, password=None, preview=False):
    # Consume the core's JSON stream. Never put account credentials on the command line.
    license_text = None
    # never depend on the translator's default: Cranelift is the backend the installer is built and timed with
    env = dict(os.environ, M27AOT_BACKEND="cranelift", M27AOT_CL_CGLUE="1")
    with sp.Popen([CORE, *args], text=True, stdout=sp.PIPE, stdin=sp.PIPE, env=env) as p:
        if password is not None:
            p.stdin.write(password + "\n")
        p.stdin.close()
        for line in p.stdout:
            try:
                event = json.loads(line)
                kind = event["event"]
            except (ValueError, TypeError, KeyError):
                # the engine's helpers print plain progress text too; never stop reading, a closed pipe kills it
                print(line.rstrip(), flush=True)
                continue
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
                note(event["title"])
            elif kind in ("error", "warn") and not (preview and event.get("code") == "license"):
                print("\n", event["text"], event.get("hint", ""))
        code = p.wait()
    require(code == (3 if preview else 0), f"Engine stopped during {args[0]} (exit {code})")
    if preview:
        require(license_text and license_text.strip(), "No Apple license returned")
    return license_text


def plain(text):
    """The graphical installer's sentences, in characters the console's font has."""
    return text.translate(str.maketrans({"\u2019": "'", "\u2018": "'", "\u201c": '"', "\u201d": '"'}))


def boot(*args, asked=None):
    """One command of anathema-boot: its JSON answer. What it logs goes into the install log, not on the screen."""
    p = sp.run([BOOT, *args], text=True, stdout=sp.PIPE, stderr=sp.PIPE,
               input=None if asked is None else json.dumps(asked))
    log(p.stderr or "")
    try:
        answer = json.loads(p.stdout)
    except ValueError:
        log(f"anathema-boot {args[0]} exit {p.returncode}")
        raise RuntimeError("The installer couldn't look at this PC. Restart from the USB drive and try again.")
    require(p.returncode == 0 and answer.get("ok"), plain(answer.get("error", "The installer couldn't do this.")))
    return answer


def verdicts():
    """What the graphical installer says about every drive, by name."""
    return {d["id"]: d for d in boot("drives")["drives"]}


def refused(v, beside=False):
    """Why a drive is not offered, by the graphical installer's rules, or None. Its size rule is left out: the sizes
    here are checked by their own numbers."""
    if v is None:
        return "This drive can't be read. Use another drive."
    if beside:
        return plain(v["beside_why"]) if v["beside_refusal"] else None
    if v["refusal"] and v["refusal"] != "TooSmall":
        return plain(v["why"])
    # no partitions, and not zeros or not readable: an encrypted drive, a RAID member, a damaged one
    return "This drive holds something that can't be recognised, or can't be read. Use another drive." if v["unrecognised"] else None


def show_refused(listing, said, beside=False, live=None):
    for d in listing:
        v = said.get(d["name"])
        if d["type"] != "disk" or d["name"] == live or (v and v["refusal"] == "BootMedium"):
            continue
        why = refused(v, beside)
        if why and re.fullmatch(r"(sd[a-z]+|nvme\d+n\d+)", d["name"]):
            print(f"  {d['name']}   {d['model']}   not offered: {why}")


def live_disk():
    # The disk the installer itself booted from. The USB menus fail closed if it can't tell.
    source = output("findmnt", "--noheadings", "--output", "SOURCE", "/run/live/medium")
    parent = output("lsblk", "--noheadings", "--nodeps", "--output", "PKNAME", source)
    require(parent, "Cannot identify the installer USB")
    return parent


def usable(d, usb=False, live=None):
    # Menu 4 takes only fixed SATA/NVMe drives, so a stick or an existing OS/data disk is never
    # a candidate there. Menu 6 takes only USB drives (which usually report removable or
    # hotplug), and never the one the installer booted from.
    if usb:
        medium = d["tran"] == "usb" and live is not None and d["name"] != live
    else:
        medium = d["tran"] in ("nvme", "sata", "ata") and not d["rm"] and not d["hotplug"]
    return (d["type"] == "disk" and medium
            and not d["ro"] and d["log-sec"] == 512
            and d["size"] >= MIN_DISK and not any(d["mountpoints"]) and not d["fstype"]
            and bool((d["serial"] or "").strip())
            and re.fullmatch(r"(sd[a-z]+|nvme\d+n\d+)", d["name"]) is not None)


def eligible(d, usb=False, live=None):
    return usable(d, usb, live) and not d.get("children") and not d["pttype"]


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


def select_disk(usb=False):
    live = live_disk() if usb else None
    listing, said = disks(), verdicts()
    show_refused(listing, said, live=live)
    candidates = [d for d in listing if eligible(d, usb, live) and not refused(said.get(d["name"]))]
    for d in candidates:
        print(f"  {d['name']}   {d['model']}   {d['size'] // GIB} GiB   serial ending {d['serial'][-6:]}")
    need = f"of at least {MIN_DISK // GIB + 1} GiB with 512-byte sectors"
    require(candidates, f"No empty USB drive {need}, other than the installer." if usb
            else f"No empty, non-removable SATA/NVMe drive {need}. "
                 "If an installation stopped halfway on it, clear it with option 9 first.")
    choice = input("Destination name (Enter cancels) > ").strip()
    matches = [d for d in candidates if d["name"] == choice]
    require(len(matches) == 1, "No destination selected")
    blank(matches[0])
    return matches[0]


def partition(path, n):
    return path + ("p" if path[-1].isdigit() else "") + str(n)


def root_room(d):
    """The most the system partition can take: everything but the boot partition and the build area."""
    return min(ROOT_MAX, (d["size"] - ESP - SCRATCH - 4 * MIB) // GIB * GIB)


def root_size(d, choice=None):
    """The system partition for `choice` (bytes, or "min", "default", "max"), clamped to what the disk has."""
    room = root_room(d)
    standard = min(ROOT_DEFAULT, room // GIB * GIB)
    want = {"min": ROOT_MIN, "default": standard, "max": room, None: standard}.get(choice, choice)
    require(isinstance(want, int) and want >= ROOT_MIN, f"The macOS partition needs at least {ROOT_MIN // GIB} GiB")
    require(want <= room, f"This drive has room for at most {room // GIB} GiB of macOS")
    return want // GIB * GIB


def choose_root(d):
    room = root_room(d) // GIB
    print(f"\nHow much of the drive should macOS get? (the rest stays unpartitioned and untouched)")
    print(f"  1  minimum  {ROOT_MIN // GIB} GiB      2  standard  {min(ROOT_DEFAULT // GIB, room)} GiB      3  all that fits  {room} GiB")
    print(f"  or type a size in GiB between {ROOT_MIN // GIB} and {room}")
    answer = input("Size (Enter for standard) > ").strip().lower().removesuffix("gib").removesuffix("g").strip()
    choice = {"": "default", "1": "min", "2": "default", "3": "max"}.get(answer)
    if choice is None:
        require(answer.isdigit(), "Type 1, 2, 3 or a number of GiB")
        choice = int(answer) * GIB
    return root_size(d, choice)


OUR_NAMES = ("Anathema EFI", "Anathema macOS", "Anathema build")
LINUX, LUKS = "0FC63DAF-8483-4772-8E79-3D69D8477DE4", "CA7D7CCB-63ED-4C53-861C-1742536059CC"


def unfinished(d, usb=False, live=None):
    """A drive that holds exactly our three partitions as `prepare` makes them and nothing else. A finished
    installation has no build partition and other types, so it is never one."""
    kids = d.get("children") or []
    if not (usable(d, usb, live) and d["pttype"] == "gpt" and len(kids) == 3):
        return False
    if any(any(c["mountpoints"]) or c.get("children") for c in kids):
        return False
    path = "/dev/" + d["name"]
    fs = {"/dev/" + c["name"]: c["fstype"] for c in kids}
    parts = gpt(path)["parts"]
    return ([(p["num"], p["name"], p["type"]) for p in parts] == [(n + 1, name, kind) for n, (name, kind) in
                                                                  enumerate(zip(OUR_NAMES, (LINUX, LINUX, LUKS)))]
            and fs.get(partition(path, 1), "?") in (None, "vfat") and fs.get(partition(path, 2), "?") in (None, "apfs")
            and fs.get(partition(path, 3), "?") is None)


def start_over():
    """Empties a drive that holds only an unfinished installation of ours, so that it can be installed on again."""
    live = live_disk()
    found = [d for d in disks() if d["name"] != live and (unfinished(d) or unfinished(d, True, live))]
    require(found, "No drive holds only an unfinished Anathema installation. The graphical installer can also erase a drive.")
    for d in found:
        print(f"  {d['name']}   {d['model']}   {d['size'] // GIB} GiB   serial ending {d['serial'][-6:]}")
    choice = input("Drive to clear (Enter cancels) > ").strip()
    d = next((d for d in found if d["name"] == choice), None)
    require(d is not None, "No drive selected")
    v = verdicts().get(d["name"])
    require(v is not None and v["refusal"] != "Group", refused(v) or "This drive is not offered.")
    seq = generation(d)
    phrase = f"START OVER {d['name']} {d['serial'][-6:]}"
    print(f"The unfinished installation on {d['model']} is removed. After that the drive is empty.")
    require(input(f"Type {phrase} to begin > ") == phrase, "Cancelled")
    require(d in disks() and (unfinished(d) or unfinished(d, True, live)), "Drive changed, cancelled")
    require(not any(holders(c["name"]) for c in d["children"]), "Drive busy")
    confirm_drive(d, seq)
    path = "/dev/" + d["name"]
    run("wipefs", "--all", *(partition(path, n) for n in (1, 2, 3)))
    run("sgdisk", "--zap-all", path)
    run("udevadm", "settle")
    print(f"{d['name']} is empty now. Choose option {'6' if d['tran'] == 'usb' else '4'} to install on it.")


def prepare(d, seq, root, usb=False):
    live = live_disk() if usb else None
    require(d in disks() and eligible(d, usb, live), "Drive changed, cancelled")
    require(ROOT_MIN <= root <= root_room(d), "Unexpected macOS size")
    path = blank(d)
    confirm_drive(d, seq)
    # Reserve the final partitions before building. Keep them unbootable until verification.
    # Their names are how "Start over" (here and in the graphical installer) knows an unfinished installation again.
    esp, mac, build = OUR_NAMES
    run("sgdisk", "-o", "-n", "1:2048:+200M", "-t", "1:8300", "-c", "1:" + esp,
        "-n", f"2:0:+{root // GIB}G", "-t", "2:8300", "-c", "2:" + mac,
        "-n", "3:0:0", "-t", "3:8309", "-c", "3:" + build, path)
    run("udevadm", "settle")
    parts = [partition(path, i) for i in (1, 2, 3)]
    for dev, expected in zip(parts, (ESP, root, None)):
        require(output("lsblk", "-ndo", "PKNAME", dev) == d["name"], "Unexpected partition parent")
        length = int(output("blockdev", "--getsize64", dev))
        require(length == expected if expected else length >= SCRATCH - 4 * GIB, "Unexpected partition size")
    return parts


def sysfs(name, field):
    return int((Path("/sys/class/block") / name / field).read_text())


def holders(name):
    return list((Path("/sys/class/block") / name / "holders").iterdir())


def tail_target():
    # The partition after the installer's own one on the stick it booted from. Everything before
    # it, including the installer, is kept; only this last partition is replaced.
    source = output("findmnt", "--noheadings", "--output", "SOURCE", "/run/live/medium")
    live = Path(source).name
    disk = next((d for d in disks() if d["name"] == live_disk()), None)
    require(disk is not None and disk["tran"] == "usb" and not disk["ro"] and disk["log-sec"] == 512
            and bool((disk["serial"] or "").strip()), "The installer disk is not a usable USB drive")
    parts = disk.get("children") or []
    number, end = sysfs(live, "partition"), sysfs(live, "start") + sysfs(live, "size")
    later = [c for c in parts if sysfs(c["name"], "partition") > number]
    require(len(later) == 1, "Expected exactly one partition after the installer partition")
    t = later[0]
    require(sysfs(t["name"], "start") >= end, "The partition overlaps the installer")
    require(not any(t["mountpoints"]) and not t.get("children"), "The partition is in use")
    require(not holders(t["name"]), "The partition is busy")
    require(sysfs(t["name"], "size") * 512 >= MIN_DISK, "The partition is too small")
    return disk, t


def prepare_tail(d, t, seq, root):
    path = "/dev/" + d["name"]
    confirm_drive(d, seq)
    num, start = sysfs(t["name"], "partition"), sysfs(t["name"], "start")
    require(ROOT_MIN <= root <= root_room({"size": sysfs(t["name"], "size") * 512}), "Unexpected macOS size")
    # Replace only the last partition, in the same place. Never zap the partition table.
    esp, mac, build = OUR_NAMES
    run("sgdisk", "-d", str(num), "-n", f"{num}:{start}:+200M", "-t", f"{num}:8300", "-c", f"{num}:{esp}",
        "-n", f"{num + 1}:0:+{root // GIB}G", "-t", f"{num + 1}:8300", "-c", f"{num + 1}:{mac}",
        "-n", f"{num + 2}:0:0", "-t", f"{num + 2}:8309", "-c", f"{num + 2}:{build}", path)
    run("udevadm", "settle")
    # The installer partition is mounted, so the kernel may not re-read the table by itself.
    sp.run(["partx", "--delete", "--nr", f"{num}:{num}", path], check=False)
    sp.run(["partx", "--add", "--nr", f"{num}:{num + 2}", path], check=False)
    run("udevadm", "settle")
    nums = (num, num + 1, num + 2)
    parts = [partition(path, n) for n in nums]
    for dev, expected in zip(parts, (ESP, root, None)):
        require(output("lsblk", "-ndo", "PKNAME", dev) == d["name"], "Unexpected partition parent")
        length = int(output("blockdev", "--getsize64", dev))
        require(length == expected if expected else length >= SCRATCH - 4 * GIB, "Unexpected partition size")
    return parts, nums


# ---- install beside other systems: only into free space, only adding partitions ----

SECTOR = 512
ALIGN = 2048  # 1 MiB in sectors
# the boot partition, the smallest macOS and the build area have to fit in the space, with a little to spare
MIN_REGION = ESP + ROOT_MIN + SCRATCH + GIB
# never reused even when empty: boot, Windows reserved and recovery partitions
KEEP_TYPES = {"C12A7328-F81F-11D2-BA4B-00A0C93EC93B", "E3C9E316-0B5C-4DB8-817D-F92DF00215AE",
              "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC", "21686148-6449-6E6F-744E-656564454649"}


def gpt(path):
    """The partition table of `path` as sfdisk reports it, normalised."""
    t = json.loads(output("sfdisk", "--json", path))["partitiontable"]
    require(t["label"] == "gpt" and t.get("sectorsize", 512) == SECTOR, "Only GPT disks with 512-byte sectors are supported here")
    parts = []
    for p in t.get("partitions", []):
        parts.append({"num": int(re.search(r"(\d+)$", p["node"]).group(1)), "start": p["start"], "size": p["size"],
                      "type": p["type"].upper(), "uuid": p.get("uuid", "").upper(), "name": p.get("name", "")})
    return {"first": t["firstlba"], "last": t["lastlba"], "parts": sorted(parts, key=lambda p: p["start"])}


def free_regions(t):
    """Unallocated 1 MiB aligned stretches of the disk that can hold an install."""
    out, cur = [], t["first"]
    for p in t["parts"] + [{"start": t["last"] + 1, "size": 0}]:
        lo, hi = -(-cur // ALIGN) * ALIGN, p["start"] // ALIGN * ALIGN
        if (hi - lo) * SECTOR >= MIN_REGION:
            out.append({"start": lo, "sectors": hi - lo, "partition": None})
        cur = max(cur, p["start"] + p["size"])
    return out


def empty_partitions(t, blank_check):
    """Partitions with no filesystem at all (`blank_check(num)` says so after reading the disk), big enough."""
    return [{"start": p["start"], "sectors": p["size"], "partition": p["num"]} for p in t["parts"]
            if p["type"] not in KEEP_TYPES and p["size"] * SECTOR >= MIN_REGION and blank_check(p["num"])]


def plan_layout(region, root):
    """Boot partition, macOS partition and build partition (start, last sector) inside the region."""
    esp = (region["start"], region["start"] + ESP // SECTOR - 1)
    mac = (esp[1] + 1, esp[1] + root // SECTOR)
    scratch = (mac[1] + 1, region["start"] + region["sectors"] - 1)
    require((scratch[1] - scratch[0] + 1) * SECTOR >= SCRATCH - 4 * MIB, "The free space is too small for the chosen size")
    return esp, mac, scratch


def new_numbers(t, reuse=None):
    used = {p["num"] for p in t["parts"]} - ({reuse} if reuse else set())
    free = [n for n in range(1, 129) if n not in used]
    nums = ([reuse] if reuse else []) + [n for n in free if n != reuse]
    require(len(nums) >= 3, "The partition table has no room for three more entries")
    return tuple(nums[:3])


def unchanged(before, after, removed=None):
    """Every partition that was there is still there, identical, except the one (empty) partition we replace."""
    now = {p["num"]: p for p in after["parts"]}
    return all(now.get(p["num"]) == p for p in before["parts"] if p["num"] != removed)


def beside_candidates(disk_list, live=None, blank_check=None):
    """(disk, table, regions) for each internal GPT disk with usable free space or an empty partition."""
    found = []
    for d in disk_list:
        if not (d["type"] == "disk" and d["tran"] in ("nvme", "sata", "ata") and not d["rm"] and not d["hotplug"]
                and not d["ro"] and d["log-sec"] == 512 and bool((d["serial"] or "").strip())
                and d["pttype"] == "gpt" and d["name"] != live
                and re.fullmatch(r"(sd[a-z]+|nvme\d+n\d+)", d["name"])):
            continue
        t = gpt("/dev/" + d["name"])
        regions = free_regions(t) + (empty_partitions(t, lambda n, d=d: blank_check(d, n)) if blank_check else [])
        if regions:
            found.append((d, t, regions))
    return found


def partition_is_blank(d, num):
    """No signature, not in use, and its first MiB reads as zeros."""
    dev = partition("/dev/" + d["name"], num)
    name = Path(dev).name
    if output("wipefs", "--no-act", "--noheadings", "--output", "TYPE", dev):
        return False
    if (Path("/sys/class/block") / name / "holders").exists() and any((Path("/sys/class/block") / name / "holders").iterdir()):
        return False
    with open(dev, "rb") as f:
        return not any(f.read(MIB))


def kept_listing(d, t, region):
    kids = {c["name"]: c for c in d.get("children") or []}
    rows = []
    for p in t["parts"]:
        if p["num"] == region["partition"]:
            continue
        c = kids.get(Path(partition("/dev/" + d["name"], p["num"])).name, {})
        rows.append(f"  {p['num']:>3}  {p['size'] * SECTOR // MIB:>8} MiB  {c.get('fstype') or 'no filesystem':<10} "
                    f"{c.get('label') or p['name']}")
    return rows


def prepare_beside(d, seq, region, root):
    """Add our three partitions inside `region`. Existing entries are never rewritten, moved or resized: only
    an empty partition the user picked is replaced. Returns the device names and the numbers used."""
    path = "/dev/" + d["name"]
    confirm_drive(d, seq)
    before = gpt(path)
    again = free_regions(before) + [r for r in [region] if r["partition"]]
    require(any(r["start"] == region["start"] and r["sectors"] == region["sectors"] for r in again),
            "The disk changed, cancelled")
    if region["partition"]:
        require(partition_is_blank(d, region["partition"]), "The partition is not empty any more")
    require(ROOT_MIN <= root <= root_room({"size": region["sectors"] * SECTOR}), "Unexpected macOS size")
    esp, mac, scratch = plan_layout(region, root)
    nums = new_numbers(before, region["partition"])
    cmd = ["sgdisk"] + (["-d", str(region["partition"])] if region["partition"] else [])
    for n, (a, b), name in zip(nums, (esp, mac, scratch), OUR_NAMES):
        cmd += ["-n", f"{n}:{a}:{b}", "-t", f"{n}:8300", "-c", f"{n}:{name}"]
    run(*cmd, path)
    run("udevadm", "settle")
    sp.run(["partx", "--add", path], check=False, stdout=sp.DEVNULL, stderr=sp.DEVNULL)
    run("udevadm", "settle")
    after = gpt(path)
    require(unchanged(before, after, region["partition"]), "An existing partition changed. Stopping.")
    require({p["num"] for p in after["parts"]} - {p["num"] for p in before["parts"]} - {region["partition"]} == set(nums)
            - ({region["partition"]} if region["partition"] else set()), "Unexpected partition table")
    parts = [partition(path, n) for n in nums]
    for dev, expected in zip(parts, (ESP, root, None)):
        length = int(output("blockdev", "--getsize64", dev))
        require(length == expected if expected else length >= SCRATCH - 4 * GIB, "Unexpected partition size")
    return parts, nums


def select_beside():
    listing, said, live = disks(), verdicts(), live_disk_or_none()
    show_refused(listing, said, True, live)

    def blank_too(d, num):
        return num in said[d["name"]]["blank_partitions"] and partition_is_blank(d, num)
    found = beside_candidates([d for d in listing if not refused(said.get(d["name"]), True)], live, blank_too)
    require(found, f"No internal GPT disk has at least {MIN_REGION // GIB + 1} GiB of free space or an empty partition.")
    options = []
    for d, t, regions in found:
        for r in regions:
            options.append((d, t, r))
    for n, (d, t, r) in enumerate(options, 1):
        what = (f"empty partition {r['partition']}" if r["partition"] else "free space")
        print(f"  {n}  {d['name']}  {d['model']}  {what}, {r['sectors'] * SECTOR // GIB} GiB at sector {r['start']}")
    pick = input("Where to install (number, Enter cancels) > ").strip()
    require(pick.isdigit() and 1 <= int(pick) <= len(options), "Nothing selected")
    d, t, r = options[int(pick) - 1]
    print(f"\nKept exactly as they are on {d['name']}:")
    print("\n".join(kept_listing(d, t, r)) or "  (nothing)")
    return d, t, r


def live_disk_or_none():
    try:
        return live_disk()
    except (RuntimeError, sp.CalledProcessError, OSError):
        return None



# ---- who logs in, with which keyboard ------------------------------------------------------------------------------

def on_screen():
    """Whether the installer is typed on the PC's own keyboard, not over a serial line."""
    try:
        return not Path("/sys/class/tty/console/active").read_text().split()[-1].startswith("ttyS")
    except (OSError, IndexError):
        return True


def choose_keyboard():
    """The layout macOS starts with, and the one this console types with from here on."""
    layouts = boot("keyboards")["keyboards"]
    while True:
        answer = input("\nKeyboard layout (Enter for English (US), ? lists them, or type a name or code) > ").strip()
        want = (answer or "us").lower()
        if want == "?":
            print("\n".join(f"  {k['id']:<16} {k['name']}" for k in layouts))
            continue
        found = [k for k in layouts if k["id"] == want] or [k for k in layouts if want in k["name"].lower()]
        if len(found) != 1:
            print("Several match, type the code: " + ", ".join(f"{k['id']} ({k['name']})" for k in found)
                  if found else "No such layout. ? lists them.")
            continue
        layout = found[0]
        if on_screen():
            boot("keymap", "--layout", layout["id"])
        elif layout["id"] != "us":
            print("On a serial line you type with your own computer's layout.")
        print(f"Keyboard: {layout['name']}")
        return layout["id"]


def ask_account(layout):
    """Full name, account name and password, by the graphical installer's rules."""
    def check(**asked):
        return boot("account", asked=asked)

    while True:
        full = input("Your full name > ").strip()
        told = check(full_name=full)
        if not told["name"]:
            break
        print(plain(told["name"]))
    suggested = told["suggested"]
    while True:
        offer = f" (Enter for {suggested})" if suggested else ""
        user = input(f"Account name{offer} > ").strip() or suggested
        problem = check(user=user)["user"]
        if not problem:
            break
        print(plain(problem))
    with warnings.catch_warnings():
        warnings.simplefilter("error", getpass.GetPassWarning)
        while True:
            password = getpass.getpass(f"New password for the account {user} > ")
            told = check(password=password, layout=layout)
            if told["password"]:
                print(plain(told["password"]))
                continue
            if told["warning"]:
                print(plain(told["warning"]))
            if password == getpass.getpass("Repeat password > "):
                return full, user, password
            print("The two passwords don't match.")


# ---- which system starts --------------------------------------------------------------------------------------------

def choose_start(question):
    """The graphical installer's question in plain text. The first choice, the other system, is preselected."""
    if question is None:
        return "other"
    print("\n" + plain(question["title"]))
    for line in question["intro"] + question["notes"]:
        print(plain(line))
    for n, c in enumerate(question["choices"], 1):
        print(f"  {n}  {plain(c['label'])}")
    while True:
        answer = input("Choose (Enter for 1) > ").strip()
        if answer in ("", "1", "2"):
            break
        print("Type 1 or 2.")
    start = question["choices"][int(answer or 1) - 1]["value"]
    if start == "macos" and question["macos_note"]:
        print(plain(question["macos_note"]))
    return start


def installed():
    """Drives that hold a finished Anathema installation."""
    return [d for d in boot("drives")["drives"] if d["installed"] and d["refusal"] != "BootMedium"]


def change_start():
    """Change which system starts first, on an installation that is there already."""
    found = installed()
    require(found, "No drive here has Anathema on it. Plug in the drive that does, then choose 10 again.")
    for n, d in enumerate(found, 1):
        print(f"  {n}  {d['id']}   {d['friendly']}   serial ending {d['serial'][-6:]}")
    pick = input("Which one (number, Enter goes back) > ").strip()
    require(pick.isdigit() and 1 <= int(pick) <= len(found), "Nothing was changed. Choose 10 to start again.")
    disk = found[int(pick) - 1]["id"]
    told = boot("change", "--disk", disk)
    plan, question = told["plan"], told["question"]
    print()
    for line in plan["found"]:
        print(plain(line))
    if plan["list"]:
        print(plain("The boot list now: " + "   ".join(plan["list"])))
    actions = []
    if question:
        print("\n" + plain(question["title"]))
        for line in question["notes"]:
            print(plain(line))
        actions += [(plain(c["label"]), c["value"]) for c in question["choices"]]
        print("Only Anathema's own start-up file and the boot settings are changed.")
    if plan["can_go_back"]:
        actions.append(("Let this drive start by itself again (for a PC whose boot menu doesn't list macOS. "
                        "Your PC may then start macOS first.)", "drive"))
    actions.append(("Start macOS once, now (the PC restarts. Take out the USB drive when the screen goes dark.)", "once"))
    for n, (label, _) in enumerate(actions, 1):
        print(f"  {n}  {label}")
    pick = input("Choose (number, Enter changes nothing) > ").strip()
    require(pick.isdigit() and 1 <= int(pick) <= len(actions), "Nothing was changed. Choose 10 to start again.")
    what = actions[int(pick) - 1][1]
    if what == "once":
        boot("once", "--disk", disk)
        run("sync")
        run("systemctl", "reboot", "--force")
        return
    print(plain(boot("change", "--disk", disk, "--start", what)["said"]))


def install(usb=False, tail=False, beside=False):
    check_assets()
    require(Path("/run/live/medium/live/filesystem.squashfs").is_file(), "Start from the installer USB")
    require(not Path(MAPPER).exists() and not WORK.is_mount(), "Workspace already in use")
    region = None
    if tail:
        disk, target = tail_target()
    elif beside:
        disk, _table, region = select_beside()
    else:
        disk = select_disk(usb)
    seq = generation(disk)
    print("This experimental system relaxes macOS security checks. Use a disposable PC.")
    if beside:
        print("Only the chosen free space (or empty partition) is used. Other partitions are not touched.")
    else:
        print("The selected drive will be erased. A failed installation can leave an incomplete partition table.")
    if tail:
        print("EXPERIMENTAL: this mode has not been verified end to end (partition rewrite, GRUB chainload, boot from USB).")
        print(f"Only partition {target['name']} ({target['size'] // GIB} GiB) of the installer USB is erased. "
              "The installer partition is kept. Do not unplug the USB until it finishes.")
    elif usb:
        print("USB target: its whole contents are lost. Do not unplug it or the installer USB until it finishes.")
    wait_online()
    Path("/run/anathema").mkdir(mode=0o700, exist_ok=True)
    with tempfile.TemporaryDirectory(dir="/run") as tmp:
        terms = engine("fetch", "--cache", tmp, preview=True)
    run("less", "-E", "-", input=terms, text=True, env=dict(os.environ, LESSSECURE="1"))
    require(input("Type AGREE to accept Apple's displayed license > ") == "AGREE", "License declined")
    layout = choose_keyboard()
    full_name, user, password = ask_account(layout)
    zone = ask_time_zone()
    root = choose_root({"size": sysfs(target["name"], "size") * 512} if tail
                       else {"size": region["sectors"] * SECTOR} if beside else disk)
    # before anything is written: what else is in this PC, and which of the two should start
    told = boot("find", "--disk", disk["name"], *(["--beside"] if beside else []))
    start = choose_start(told["question"])
    if told["question"]:
        print(plain(told["question"]["after"][start]))
    if beside:
        phrase = f"INSTALL BESIDE {disk['name']} {disk['serial'][-6:]}"
        print(f"Install into {region['sectors'] * SECTOR // GIB} GiB of {disk['model']}. macOS gets {root // GIB} GiB. "
              "Everything listed above is kept.")
    elif tail:
        phrase = f"ERASE PARTITION {target['name']} {disk['serial'][-6:]}"
        print(f"Erase {target['name']} of {disk['model']}, including all data on it. macOS gets {root // GIB} GiB.")
    else:
        phrase = f"ERASE {'USB ' if usb else ''}{disk['name']} {disk['serial'][-6:]}"
        print(f"Erase {disk['model']} ({disk['size'] // GIB} GiB), including all data. macOS gets {root // GIB} GiB.")
    require(input(f"Type {phrase} to begin > ") == phrase, "Cancelled")
    if beside:
        (efi, apfs, scratch), nums = prepare_beside(disk, seq, region, root)
    elif tail:
        (efi, apfs, scratch), nums = prepare_tail(disk, target, seq, root)
    else:
        efi, apfs, scratch = prepare(disk, seq, root, usb)
        nums = (1, 2, 3)
    WORK.mkdir(mode=0o700, exist_ok=True)
    run("cryptsetup", "open", "--type", "plain", "--allow-discards", "--cipher", "aes-xts-plain64",
        "--key-size", "512", "--key-file", "-", scratch, "anathema-build", input=os.urandom(64))
    try:
        run("mkfs.ext4", "-q", "-m", "0", "-E", "nodiscard", MAPPER)
        run("mount", "-o", "nodev,nosuid,discard", MAPPER, WORK)
        try:
            os.environ["TMPDIR"] = str(WORK)
            watch_scratch()
            cache, out = WORK / "cache", WORK / "out"
            digest = hashlib.sha256(terms.encode()).hexdigest()
            note("downloading macOS 27.3")
            seen = engine("fetch", "--cache", cache, "--accept-license", "--license-sha256", digest)
            require(seen == terms, "License changed. Installation stopped.")
            # the engine writes the macOS volume straight onto its partition, so check the drive first
            confirm_drive(disk, seq)
            engine("build", "--cache", cache, "--out", out, "--assets", ASSETS, "--installed",
                   "--target", apfs, "--clang", CLANG, "--size", str(root), "--aot", "all",
                   "--jobs", str(max(2, os.cpu_count() or 2)), "--user", user, "--full-name", full_name,
                   "--keyboard", layout, "--timezone", zone, "--password-stdin", password=password)
            confirm_drive(disk, seq)
            note("writing the boot partition and finishing the drive. Do not interrupt.")
            os.environ.pop("TMPDIR", None)
            # the graphical installer's last steps: boot files (with the start menu where another system is in this PC),
            # the final partition table, the loader's name and the boot entries. It closes the build area itself.
            done = boot("place", "--disk", disk["name"], "--generation", seq, "--esp", str(nums[0]),
                        "--macos", str(nums[1]), "--build", str(nums[2]), "--out", str(out), "--start", start,
                        *(["--beside"] if beside else []))
        finally:
            os.environ.pop("TMPDIR", None)
            if WORK.is_mount():
                run("umount", WORK)
    finally:
        if Path(MAPPER).exists():
            run("cryptsetup", "close", "anathema-build")
    run("sync")
    note(f"done. peak RAM in use {PEAK['used_mib']} MiB, peak scratch {PEAK['scratch_gib']:.1f} GiB of {SCRATCH // GIB}.")
    print("\nShut down and take out the installer's USB drive.")
    for line in done["said"]:
        print(plain(line))
    if not done["said"]:
        print("If macOS doesn't start: press the boot-menu key as the PC starts (F12 on most PCs; F8, F9, F11 or Esc on "
              "others) and choose this drive.")


def main():
    check_assets()
    watch_memory()
    # anathema-boot never offers or searches the drive the installer started from
    BOOT_DISK.parent.mkdir(mode=0o700, exist_ok=True)
    live = live_disk_or_none()
    if live:
        BOOT_DISK.write_text(live + "\n")
    print("\nAnathema 27.3 | Online installer\n")
    print("A dedicated empty SSD is required. Nothing is written until you confirm erasure.")
    while True:
        try:
            print("\n1  Hardware check     2  Configure network     3  Test HTTPS")
            print("4  Install on blank SSD    5  Check Apple package    6  Install on blank USB")
            print("7  Install on this USB's last partition (experimental)")
            print("8  Install beside other systems, in free space (keeps everything else)")
            print("9  Start over on a drive with an unfinished installation    0  Power off")
            print("10 Change which system starts first (for a PC that has Anathema already)")
            choice = input("Choose > ").strip()
            if choice == "1":
                engine("check")
            elif choice == "2":
                run("nmtui")
            elif choice == "3":
                wait_online()
                run("nmcli", "device", "status")
                run("curl", "--fail", "--silent", "--show-error", "--max-time", "25",
                    "--output", "/dev/null", "https://www.apple.com/")
                print("Apple HTTPS reachable")
            elif choice == "4":
                install()
            elif choice == "6":
                install(usb=True)
            elif choice == "7":
                install(tail=True)
            elif choice == "8":
                install(beside=True)
            elif choice == "9":
                start_over()
            elif choice == "10":
                change_start()
            elif choice == "5":
                wait_online()
                with tempfile.TemporaryDirectory(dir="/run") as tmp:
                    engine("fetch", "--cache", tmp, preview=True)
                print("27.3 package found. License not accepted. Full download not started.")
            elif choice == "0":
                # the live medium is read-only and the installer has synced: skip the noisy unmount of it
                run("sync")
                run("systemctl", "poweroff", "--force")
                return
        except (OSError, ValueError, RuntimeError, sp.CalledProcessError, getpass.GetPassWarning, KeyboardInterrupt) as err:
            print("\nStopped.", err)
            print("Choose a number below to try again. If it stops again, take a photo of this screen and ask in the "
                  "Anathema Discord: discord.gg/ZSQxYC8RT7")


if __name__ == "__main__":
    if sys.argv[1:] == ["--check-assets"]:
        check_assets()
    else:
        main()
