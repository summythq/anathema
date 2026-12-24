#!/usr/bin/env python3
"""What the drive screen says about drives that hold something, in QEMU with image files as drives.

  e2e-partitions.py anathema-installer.img reasons --license-sha256 HEX --out DIR

`reasons` attaches a full drive like one Windows is on, a Linux drive whose free space is in pieces, an old drive with an
MBR and an empty one, looks at each on the screen, and compares every byte of all of them before and after: looking must
change nothing. The others install where a section was: they mark it, read the plan, type the word, install, start the drive once,
and compare every byte of every section that stays, sector 0, the table's other entries and a second drive:
  windows     the big section of a Windows-like drive (full, nothing free): Windows leaves the boot list, macOS starts
  bitlocker   the same, locked
  two-linux   the second of two Linux systems, "which starts" left as it is: the second leaves the start menu and the boot
              list, the first starts
  full        two sections side by side on a drive without free space, two others stay; macOS is chosen to start first, and
              the system that stays can still be started
  cuts        two-linux with macOS chosen, but the PC loses power three times on the way
With --other-loader the other system is started by a program of ours, to see which system the PC really starts.
Never point this at real disks: it makes its own sparse files and refuses names that exist.
"""
import argparse
import hashlib
import json
import os
import secrets
import shutil
import struct
import subprocess
import sys
import time
import uuid
from importlib.machinery import SourceFileLoader
from pathlib import Path

HERE = Path(__file__).resolve().parent
eb = SourceFileLoader("e2e_beside", str(HERE / "e2e-beside.py")).load_module()
ENV = eb.ENV
MIB, GIB = 1 << 20, 1 << 30
nv = SourceFileLoader("nvram", str(HERE / "nvram.py")).load_module()
# testos built: the program that stands in for the other system's boot loader
OTHER_LOADER = None
ESP_T, LINUX_T = eb.ESP_T, eb.LINUX_T
MSR_T = "E3C9E316-0B5C-4DB8-817D-F92DF00215AE"
DATA_T = "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7"
WINRE_T = "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC"


# where each system keeps its boot loader
LOADERS = {"Microsoft": "Microsoft/Boot/bootmgfw.efi", "ubuntu": "ubuntu/shimx64.efi", "fedora": "fedora/shimx64.efi", "debian": "debian/shimx64.efi"}


def entry_file(folder):
    return "\\EFI\\" + LOADERS[folder].replace("/", "\\")


def make_drive(path, size, parts):
    """parts: (type, start MiB, size MiB, name, what). `what` is esp:FOLDER, ntfs, bitlocker, ext4 or raw. Every section
    gets random data at its first and last MiB (behind the signature) and in the middle."""
    eb.make_gpt(path, size, [(t, s * 2048, (s + n) * 2048 - 1, name) for t, s, n, name, _ in parts])
    fill(path, [(s * MIB, n * MIB, what) for _, s, n, _, what in parts])


def fill(path, sections):
    for start, size, what in sections:
        if what.startswith("esp:"):
            fat = f"{path}@@{start}"
            subprocess.run(["mformat", "-i", fat, "-F", "-T", str(size // 512), "-v", "ESP", "::"], check=True, env=ENV)
            # what a real one holds: the system's own folder, and a copy of its loader where firmware looks without an entry
            subprocess.run(["mmd", "-i", fat, "::EFI", "::EFI/" + what[4:], "::EFI/other", "::EFI/BOOT"], check=True, env=ENV)
            note = Path(str(path) + ".note")
            note.write_bytes(os.urandom(100000))
            loader = OTHER_LOADER or note
            if what[4:] == "Microsoft":
                subprocess.run(["mmd", "-i", fat, "::EFI/Microsoft/Boot"], check=True, env=ENV)
            for put, to in ((note, what[4:] + "/data.bin"), (loader, LOADERS[what[4:]]), (loader, "BOOT/BOOTX64.EFI")):
                subprocess.run(["mcopy", "-i", fat, str(put), "::EFI/" + to], check=True, env=ENV)
            note.write_text(f"{what[4:]} on {Path(path).stem}\n")
            subprocess.run(["mcopy", "-i", fat, str(note), "::EFI/other/name.txt"], check=True, env=ENV)
            note.unlink()
            continue
        with open(path, "r+b") as f:
            if what == "ext4":
                # a real file system, made in the file at the section's place
                subprocess.run(["mke2fs", "-q", "-F", "-t", "ext4", "-L", "linux", "-E", f"offset={start},lazy_itable_init=1,lazy_journal_init=1", str(path), f"{size // 1024}k"], check=True, stderr=subprocess.DEVNULL)
                at = [start + size // 2]
            else:
                sig = {"ntfs": b"\xeb\x52\x90NTFS    ", "bitlocker": b"\xeb\x58\x90-FVE-FS-"}.get(what)
                if sig:
                    f.seek(start)
                    f.write(sig.ljust(510, b"\0") + b"\x55\xaa")
                at = [start + 4096 * 17, start + size // 2, start + size - MIB]
            for a in at:
                f.seek(a)
                f.write(os.urandom(min(MIB, size // 4) - 4096 * 17 if a == start + 4096 * 17 else min(MIB, size // 4)))


def make_mbr(path, size, parts):
    """An old drive: (type byte, start MiB, size MiB, what) in the four slots of sector 0."""
    mbr = bytearray(os.urandom(440).ljust(512, b"\0"))
    for i, (t, s, n, _) in enumerate(parts):
        struct.pack_into("<BBBBBBBBII", mbr, 446 + 16 * i, 0x80 if i == 0 else 0, 0xFE, 0xFF, 0xFF, t, 0xFE, 0xFF, 0xFF, s * 2048, n * 2048)
    mbr[510:512] = b"\x55\xaa"
    with open(path, "xb") as f:
        f.truncate(size)
        f.write(mbr)
    fill(path, [(s * MIB, n * MIB, what) for _, s, n, what in parts])


def windows_like(path, gib, what="ntfs"):
    total = gib * 1024
    make_drive(path, gib * GIB, [(ESP_T, 1, 100, "EFI system partition", "esp:Microsoft"), (MSR_T, 101, 16, "Microsoft reserved partition", "raw"),
                                 (DATA_T, 117, total - 117 - 700, "Basic data partition", what), (WINRE_T, total - 700, 699, "", "ntfs")])


def reasons(a):
    out = a.out
    win, linux, old, empty = out / "windows.raw", out / "linux.raw", out / "old.raw", out / "empty.raw"
    windows_like(win, 300)
    make_drive(linux, 400 * GIB, [(ESP_T, 1, 512, "EFI", "esp:ubuntu"), (LINUX_T, 60_000, 150_000, "root", "ext4"), (LINUX_T, 280_000, 60_000, "home", "ext4")])
    make_mbr(old, 250 * GIB, [(7, 1, 100, "ntfs"), (7, 101, 200_000, "ntfs")])
    with open(empty, "xb") as f:
        f.truncate(200 * GIB)
    drives = [(win, "WINDOWS000001"), (linux, "LINUX00000001"), (old, "OLDDRIVE00001"), (empty, "EMPTY00000001")]
    before = {s: eb.digest_whole(p) for p, s in drives}
    run = eb.Run(a, "install", drives)
    d, seen, checks = run.d, {}, {}
    try:
        st = run.to_disk_screen()
        for x in st["disks"]:
            seen[x["serial"]] = {"table": x["table"], "systems": x["systems"], "refusal": x["refusal"], "parts": [(p["number"], p["kind"], p["fs"], p["reserved"]) for p in x["parts"]]}
        for _, serial in drives:
            run.pick_drive(serial)
            w = d.widgets()
            ticks = [(x["label"], x["enabled"]) for x in w if x["kind"] == "tick"]
            install = next(x["enabled"] for x in w if x["label"] == "Install…")
            seen[serial].update(ticks=ticks, install=install)
            run.shot(f"disk-{serial}")
            if any(x["label"] == "How to make room…" for x in w):
                d.click("How to make room…")
                time.sleep(1)
                seen[serial]["room"] = [x["label"] for x in d.widgets() if x["kind"] not in ("button", "link")][-12:]
                run.shot(f"room-{serial}")
                d.click("Close")
                time.sleep(1)
        off = lambda serial, text: any(text in label and not on for label, on in seen[serial]["ticks"])
        checks = {
            "windows: full, nothing ticked, install shut": off("WINDOWS000001", "there’s no empty space") and not seen["WINDOWS000001"]["install"],
            "linux: free space in pieces": off("LINUX00000001", "in 3 pieces") and not seen["LINUX00000001"]["install"],
            "mbr: the old kind of table": off("OLDDRIVE00001", "(MBR)") and not seen["OLDDRIVE00001"]["install"],
            "empty: ready to install": seen["EMPTY00000001"]["install"] and not seen["EMPTY00000001"]["ticks"],
        }
    finally:
        run.finish()
    for p, s in drives:
        checks[f"{s}: every byte as before"] = eb.digest_whole(p) == before[s]
    finish(a, "reasons", {"seen": seen, "checks": checks})


def raw_entries(path):
    with open(path, "rb") as f:
        f.seek(1024)
        e = f.read(128 * 128)
    return [e[i * 128:(i + 1) * 128] for i in range(128)]


def other_first(a, disk, folder):
    """Firmware settings in which the other system has its own entry and is first, as on the PC it was installed on."""
    vars_ = a.out / "firmware-vars-before.fd"
    shutil.copyfile(a.ovmf_vars, vars_)
    number = next(i for i, r in enumerate(raw_entries(disk)) if r[:16] == eb.guid_bytes(ESP_T)) + 1
    r = raw_entries(disk)[number - 1]
    nv.add(vars_, "Boot0000", nv.load_option("The other system", number, *struct.unpack_from("<QQ", r, 32), r[16:32], entry_file(folder)))
    nv.add(vars_, "BootOrder", struct.pack("<H", 0))
    a.ovmf_vars = str(vars_)


def sha_section(path, first, last):
    """sha256 of the contents of a range of sectors: every MiB that isn't all zeros, with its place. Holes in the file are
    zeros and are skipped, so a 100 GB section takes seconds; where the holes are makes no difference."""
    h, pos, end = hashlib.sha256(), first * 512, (last + 1) * 512
    with open(path, "rb", buffering=0) as f:
        while pos < end:
            try:
                data = os.lseek(f.fileno(), pos, os.SEEK_DATA)
            except OSError:
                break
            # whole MiB counted from the start of the section, so the same bytes always make the same pieces
            pos = max(pos, data - (data - first * 512) % MIB)
            if pos >= end:
                break
            b = os.pread(f.fileno(), min(MIB, end - pos), pos)
            if b.strip(b"\0"):
                h.update(f"{pos}:".encode() + b)
            pos += len(b)
    return h.hexdigest()


def look_at(disk, by, numbers):
    """Everything on the two drives that has to stay, apart from the sections in `numbers`."""
    stays = {i + 1: struct.unpack_from("<QQ", e, 32) for i, e in enumerate(raw_entries(disk)) if e[:16] != bytes(16) and i + 1 not in numbers}
    return lambda: {"sector 0": eb.sha_range(disk, 0, 0), "bystander": eb.digest_whole(by), **{f"section {n}": sha_section(disk, *r) for n, r in stays.items()}, **{f"entry {n}": raw_entries(disk)[n - 1].hex() for n in stays}}


def file_systems(disk):
    """e2fsck, reading only, of every ext4 section: {number: exit code}. 0 is a file system without a fault."""
    out = {}
    for i, e in enumerate(raw_entries(disk)):
        first, last = struct.unpack_from("<QQ", e, 32)
        with open(disk, "rb") as f:
            f.seek(first * 512 + 1080)
            if e[:16] == bytes(16) or f.read(2) != b"\x53\xef":
                continue
        out[i + 1] = subprocess.run(["e2fsck", "-f", "-n", f"{disk}?offset={first * 512}"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode
    return out


def ask_and_confirm(run, marks, numbers, expect, unwritten=None):
    """From the drive screen to the running installation: mark, read the plan, type the word."""
    d = run.d
    run.pick_drive("DELETE0000001")
    d.click("Choose partitions…")
    time.sleep(1)
    for text, _ in marks:
        w = next(x for x in d.widgets() if x["kind"] == "tick" and text in x["label"])
        d.click(x=w["x"] + 12, y=w["y"] + w["h"] / 2)
        time.sleep(0.5)
    run.shot("plan")
    d.click("Use this plan")
    time.sleep(1)
    run.shot("chosen")
    if unwritten:
        unwritten()
    d.click("Install…")
    time.sleep(2.8)
    if eb.which_system(run, expect == "mac") != (expect != "gone"):
        raise SystemExit("which system starts was " + ("asked although none is left" if expect == "gone" else "not asked"))
    asked = d.state()["ui"].get("dialog_drive") or {}
    if asked.get("serial") != "DELETE0000001" or sorted(asked.get("deletes") or []) != sorted(numbers) or not asked.get("asks_for_a_word"):
        raise SystemExit(f"not the question that was expected: {asked}")
    d.click("Type “delete” to go on")
    d.type("delete")
    # the red button waits for two seconds without a key
    time.sleep(3)
    run.shot("question")
    d.click("Delete and install")


def to_the_end(run, result, checks):
    d = run.d
    while True:
        st = d.state()
        i = st["install"]
        if i["phase"] in ("Done", "Failed", "Stopped") or run.proc.poll() is not None:
            break
        time.sleep(10)
    run.shot("end")
    result.update(phase=i["phase"], failure=i["failure"], seconds=round(i["elapsed"], 1))
    checks["installed"] = i["phase"] == "Done"
    save_log(run)
    try:
        d.click("Shut down", kind="button")
        run.proc.wait(timeout=90)
    except (run.dbg.DebugError, OSError, subprocess.TimeoutExpired):
        pass


def save_log(run):
    (run.out / f"{run.name}.log").write_text("".join(f"{l['t']:9.1f} {l['source']:9} {l['text']}\n" for l in run.d.call("logs", since=0)["lines"]))


def other_starts(a, disk, by, vars_, name):
    """Starts the PC with both drives, as the firmware's entries say: which system comes up?"""
    stock = argparse.Namespace(ovmf_code=a.ovmf_code, ovmf_vars=str(vars_))
    disks = []
    for i, (f, serial) in enumerate(((disk, "DELETE0000001"), (by, "BYSTANDER0001"))):
        # snapshot: this start must not be able to change the drives
        disks += ["-drive", f"if=none,id=d{i},format=raw,file={f},snapshot=on", "-device", f"nvme,serial={serial},drive=d{i}"]
    proc = eb.e2e.qemu(stock, name, a.out, disks, False, 2048, 2, "host")
    try:
        proc.wait(timeout=120)
    except subprocess.TimeoutExpired:
        proc.terminate()
        proc.wait()
    text = (a.out / name / "serial.log").read_bytes().decode("latin-1")
    return next((l.split("STARTED:")[1].strip() for l in text.splitlines() if "OTHER SYSTEM STARTED:" in l), None)


def start_settings(disk):
    """The start menu's settings on our boot partition, None when there are none."""
    first = next(e[2] for e in eb.read_table(disk)[3] if e[4] == "Anathema EFI")
    r = subprocess.run(["mtype", "-i", f"{disk}@@{first * 512}", "::anathema/start.cfg"], capture_output=True, text=True, env=ENV)
    return r.stdout if r.returncode == 0 else None


def check_starts(a, disk, by, password, run, before_order, compare, checks, result, expect, folder, deleted=None):
    """What the firmware and the start menu hold after the installation, and which system the PC really starts.
    `expect`: "gone", nothing but macOS is left; "mac" or "other", which of the two was chosen to start. `folder`: of the
    other system's loader. `deleted`: the folder of a system that was deleted."""
    after = nv.entries(run.nvram)
    result["start entries"] = {"before": before_order, "after": after}
    file = lambda n: (after["entries"].get(n, {}).get("file") or "").lower()
    order = after["order"]
    ours = [n for n in order if after["entries"].get(n, {}).get("label") == "Anathema"]
    theirs = [n for n in after["entries"] if file(n) == entry_file(folder).lower()]
    checks["our entry is in the start order, once"] = len(ours) == 1
    if deleted:
        checks["the deleted system is not in the boot list"] = not any(f"\\{deleted.lower()}\\" in file(n) for n in after["entries"])
    settings = result["start settings"] = start_settings(disk)
    if expect == "gone":
        checks["no start menu for a system that is gone"] = settings is None
        checks["macOS is first, there being no other system"] = order[:1] == ours[:1]
    else:
        checks["the system that stays has its entry"] = len(theirs) >= 1
        if not ours or not theirs:
            return
        chosen = "macos" if expect == "mac" else "other"
        checks["the start menu names the system that stays"] = bool(settings) and f"path={entry_file(folder)}" in settings and f"default={chosen}" in settings
        checks["the start order is the one chosen"] = order[:2] == [ours[0], theirs[0]] if expect == "mac" else order[0] == theirs[0] and order[-1] == ours[0]
    rest = lambda o: [n for n in o if n not in ours and n not in theirs and after["entries"].get(n)]
    checks["the rest of the start order is as it was"] = rest(order) == rest(before_order["order"])
    vars_ = a.out / "firmware-vars-after-install.fd"
    shutil.copyfile(run.nvram, vars_)
    if a.skip_boot:
        return
    if expect == "other":
        if OTHER_LOADER:
            result["the first start"] = other_starts(a, disk, by, vars_, "first-start")
            checks["the first start is the system that stays"] = result["the first start"] == f"{folder} on disk"
        return
    try:
        eb.boot_other(a, disk, by, password, vars_, by_entries=True)
        checks["the first start is macOS, to the login window"] = True
    except SystemExit as e:
        checks["the first start is macOS, to the login window"], result["start"] = False, str(e)
    # the other system's boot files too: macOS must not write a loader into an EFI partition that isn't its own
    compare("macOS started")
    if not OTHER_LOADER:
        return
    again = a.out / "boot-vars.fd"
    if expect == "mac":
        # as the person does who picks it in the boot menu
        nv.add(again, "BootNext", struct.pack("<H", theirs[0]))
    result["the second start"] = other_starts(a, disk, by, again, "second-start")
    if expect == "mac":
        checks["the system that stays still starts"] = result["the second start"] == f"{folder} on disk"
    else:
        checks["the second start is not the deleted system"] = result["the second start"] is None


def delete(a, name, disk, marks, expect, folder, deleted=None):
    """marks: a piece of the label of every section to tick, and its number."""
    out, by, numbers = a.out, a.out / "bystander.raw", [n for _, n in marks]
    eb.e2e.make_bystander(by, 150)
    if expect == "gone":
        no_windows_on(by)
    other_first(a, disk, folder)
    look = look_at(disk, by, numbers)
    before, sound = look(), {n: c for n, c in file_systems(disk).items() if n not in numbers}
    password = "e2e-" + secrets.token_hex(5)
    checks, result = {"what stays is sound before": set(sound.values()) <= {0}}, {}
    if OTHER_LOADER:
        result["the start before"] = other_starts(a, disk, by, a.ovmf_vars, "start-before")
        checks["the other system starts before"] = bool(result["the start before"])
    compare = lambda when: checks.update({f"{when}: {k} as before": v == before[k] for k, v in look().items()})
    run = eb.Run(a, "install", [(disk, "DELETE0000001"), (by, "BYSTANDER0001")])
    try:
        run.to_disk_screen()
        before_order = nv.entries(run.nvram)
        ask_and_confirm(run, marks, numbers, expect, lambda: compare("before the question"))
        run.account(password)
        to_the_end(run, result, checks)
    finally:
        run.finish()
    compare("installed")
    names = [e[4] for e in eb.read_table(disk)[3]]
    checks["our two partitions are there, once"] = names.count("Anathema EFI") == 1 and names.count("Anathema macOS") == 1 and "Anathema build" not in names
    checks["what stays is sound"] = all(file_systems(disk).get(n) == 0 for n in sound)
    if checks["installed"]:
        check_starts(a, disk, by, password, run, before_order, compare, checks, result, expect, folder, deleted)
    finish(a, name, {**result, "names": names, "checks": checks})


def cuts(a):
    """The PC loses power in the middle of it, three times, each time further on: QEMU is killed. After each the installer is
    started again and has to offer a way on; what stays is compared every time. The fourth attempt is let through."""
    disk, by, marks = a.out / "disk.raw", a.out / "bystander.raw", [("157 GB", 3)]
    two_linux_drive(disk)
    eb.e2e.make_bystander(by, 150)
    other_first(a, disk, "debian")
    look = look_at(disk, by, [3])
    before, checks, result = look(), {}, {"cuts": []}
    compare = lambda when: checks.update({f"{when}: {k} as before": v == before[k] for k, v in look().items()})
    stage = lambda s, i: next((x for x in s["install"]["stages"] if x["id"] == i), {"done": 0, "state": ""})
    points = [("while the drive is prepared", lambda s: s["install"]["phase"] == "Running" and raw_entries(disk)[2] != old),
              ("while macOS is downloaded", lambda s: stage(s, "download")["done"] > 500_000_000),
              ("while programs are translated", lambda s: stage(s, "translate")["done"] > 0), (None, None)]
    old, password = raw_entries(disk)[2], "e2e-" + secrets.token_hex(5)
    if a.short:
        points = points[:2] + [(None, None)]
    first = True
    for n, (when, there) in enumerate(points):
        run = eb.Run(a, f"attempt-{n + 1}", [(disk, "DELETE0000001"), (by, "BYSTANDER0001")])
        d = run.d
        try:
            run.to_disk_screen()
            before_order = nv.entries(run.nvram)
            run.shot("drives")
            run.pick_drive("DELETE0000001")
            if any(w["label"] == "Start over…" for w in d.widgets()):
                result["cuts"][-1]["offered"] = "start over"
                d.click("Start over…")
                time.sleep(2.8)
                run.shot("start-over")
                d.click("Erase it")
                d.wait(test=lambda s: s["ui"]["dialog"] == "StartOver" and any(w["label"] == "Close" for w in d.widgets()), timeout=180)
                d.click("Close")
                time.sleep(2)
                compare(f"started over after cut {n}")
                checks[f"started over after cut {n}: ours are gone"] = not any("Anathema" in e[4] for e in eb.read_table(disk)[3])
                run.pick_drive("DELETE0000001")
                run.shot("after-start-over")
                first = False
                if a.short and when is None:
                    result["short"] = "the installation after the cuts was left out"
                    break
            elif not first:
                raise SystemExit("neither a new plan nor Start over was offered")
            if raw_entries(disk)[2] == old:
                if n:
                    result["cuts"][-1].setdefault("offered", "the same plan")
                ask_and_confirm(run, marks, [3], "mac")
            else:
                # the deleted section is free space now, and installing there deletes nothing
                tick = next(w for w in d.widgets() if w["kind"] == "tick" and "empty space" in w["label"].lower())
                d.click(x=tick["x"] + 12, y=tick["y"] + tick["h"] / 2)
                time.sleep(1)
                d.click("Install…")
                time.sleep(2.8)
                eb.which_system(run)
                run.shot("question")
                d.click("Install next to it")
            if when is None:
                run.account(password)
                to_the_end(run, result, checks)
            else:
                if n == 2:
                    run.account(password)
                end = time.monotonic() + 3600
                while not there(d.state()):
                    if time.monotonic() > end or d.state()["install"]["phase"] == "Failed":
                        save_log(run)
                        raise SystemExit(f"never got to the point {when!r}")
                    time.sleep(0.02 if n == 0 else 1)
                run.proc.kill()
                run.proc.wait()
                result["cuts"].append({"when": when})
        finally:
            run.finish()
        # the settings of the firmware survive a power cut
        shutil.copyfile(run.nvram, a.out / f"vars-{n + 1}.fd")
        a.ovmf_vars = str(a.out / f"vars-{n + 1}.fd")
        compare(f"cut {n + 1}" if when else "installed")
    checks["what stays is sound"] = file_systems(disk).get(2) == 0
    if checks.get("installed"):
        # after a cut nobody remembers what was deleted: its entry may stay, but it is not the one the menu starts
        check_starts(a, disk, by, password, run, before_order, compare, checks, result, "mac", "debian")
    finish(a, "cuts", {**result, "checks": checks})


def windows(a):
    windows_like(a.out / "disk.raw", 200)
    delete(a, "windows", a.out / "disk.raw", [("Windows files, 2", 3)], "gone", "Microsoft", "Microsoft")


def bitlocker(a):
    windows_like(a.out / "disk.raw", 200, "bitlocker")
    delete(a, "bitlocker", a.out / "disk.raw", [("locked with BitLocker", 3)], "gone", "Microsoft", "Microsoft")


def two_linux_drive(path):
    """Debian and Ubuntu on one drive with a shared EFI partition, each with the grub.cfg that names its own file system."""
    make_drive(path, 300 * GIB, [(ESP_T, 1, 512, "EFI", "esp:debian"), (LINUX_T, 513, 100_000, "first", "ext4"), (LINUX_T, 100_513, 150_000, "second", "ext4")])
    fat = f"{path}@@{MIB}"
    subprocess.run(["mmd", "-i", fat, "::EFI/ubuntu"], check=True, env=ENV)
    subprocess.run(["mcopy", "-i", fat, str(OTHER_LOADER or __file__), "::EFI/ubuntu/shimx64.efi"], check=True, env=ENV)
    for folder, at in (("debian", 513 * MIB), ("ubuntu", 100_513 * MIB)):
        with open(path, "rb") as f:
            f.seek(at + 1024 + 104)
            ident = str(uuid.UUID(bytes=f.read(16)))
        cfg = Path(str(path) + ".cfg")
        cfg.write_text(f"search.fs_uuid {ident} root\nset prefix=($root)/boot/grub\n")
        subprocess.run(["mcopy", "-i", fat, str(cfg), f"::EFI/{folder}/grub.cfg"], check=True, env=ENV)
        cfg.unlink()


def no_windows_on(path):
    """The second drive made plainly a Linux data drive: with an NTFS that can't be read it could be home to the Windows
    that is deleted, and then, rightly, nothing of Windows is taken away."""
    with open(path, "r+b") as f:
        f.seek(411648 * 512 + 3)
        f.write(bytes(8))
        f.seek(411648 * 512 + 1080)
        f.write(b"\x53\xef")


def two_linux(a):
    two_linux_drive(a.out / "disk.raw")
    delete(a, "two-linux", a.out / "disk.raw", [("157 GB", 3)], "other", "debian", "ubuntu")


def full(a):
    total = 250 * 1024
    make_drive(a.out / "disk.raw", 250 * GIB, [(ESP_T, 1, 512, "EFI", "esp:fedora"), (LINUX_T, 513, 60_000, "root", "ext4"), (LINUX_T, 60_513, 70_000, "home", "ext4"), (DATA_T, 130_513, 60_000, "data", "ntfs"), (LINUX_T, 190_513, total - 190_514, "more", "ext4")])
    delete(a, "full", a.out / "disk.raw", [("73 GB", 3), ("Windows files", 4)], "mac", "fedora")


def finish(a, name, result):
    result["ok"] = bool(result["checks"]) and all(result["checks"].values())
    text = json.dumps(result, indent=1, ensure_ascii=False)
    (a.out / f"{name}.json").write_text(text + "\n")
    print(text, flush=True)
    if not result["ok"]:
        raise SystemExit("FAILED: " + ", ".join(k for k, v in result["checks"].items() if not v))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("image", type=Path, help="the installer's USB stick image")
    ap.add_argument("scenario", choices=["reasons", "windows", "bitlocker", "two-linux", "full", "cuts"])
    ap.add_argument("--other-loader", type=Path, help="testos/ built for x86_64-unknown-uefi: then the other system has to start before and after")
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--license-sha256", required=True)
    ap.add_argument("--port", type=int, default=17940)
    ap.add_argument("--mem", type=int, default=3000)
    ap.add_argument("--smp", type=int, default=2)
    ap.add_argument("--boot-mem", type=int, default=6144)
    ap.add_argument("--boot-smp", type=int, default=4)
    ap.add_argument("--seconds", type=int, default=900)
    ap.add_argument("--short", action="store_true", help="cuts: two cuts and starting over, without the installation at the end (enough with --mem 2048)")
    ap.add_argument("--skip-boot", action="store_true")
    ap.add_argument("--ovmf-code")
    ap.add_argument("--ovmf-vars")
    a = ap.parse_args()
    if not a.ovmf_code:
        found = next(((c, v) for c, v in eb.e2e.OVMF if os.path.exists(c) and os.path.exists(v)), None)
        if not found:
            raise SystemExit("OVMF not found")
        a.ovmf_code, a.ovmf_vars = found
    global OTHER_LOADER
    OTHER_LOADER = a.other_loader and a.other_loader.resolve(strict=True)
    a.out = a.out.resolve()
    a.out.mkdir(parents=True, exist_ok=True)
    globals()[a.scenario.replace("-", "_")](a)


if __name__ == "__main__":
    sys.exit(main())
