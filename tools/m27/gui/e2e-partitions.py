#!/usr/bin/env python3
"""What the drive screen says about drives that hold something, in QEMU with image files as drives.

  e2e-partitions.py anathema-installer.img reasons --license-sha256 HEX --out DIR

`reasons` attaches a full drive like one Windows is on, a Linux drive whose free space is in pieces, an old drive with an
MBR and an empty one, looks at each on the screen, and compares every byte of all of them before and after: looking must
change nothing. The others install where a section was: they mark it, read the plan, type the word, install, start the drive once,
and compare every byte of every section that stays, sector 0, the table's other entries and a second drive:
  windows     the big section of a Windows-like drive (full, nothing free)
  bitlocker   the same, locked
  two-linux   the second of two Linux systems; the first stays
  full        two sections side by side on a drive without free space, two others stay
With --standin STANDIN.efi (tools/m27/fwsim on agent/firmware-sim builds it) the other systems of these drives are programs that
say their name and end. Each is started before the installation, and afterwards twice: by its own path with fresh firmware
settings, and with the settings the installation left, once macOS had its one start. Which system comes up then is noted;
that every other system still can is a check.
Never point this at real disks: it makes its own sparse files and refuses names that exist.
"""
import argparse
import json
import os
import struct
import subprocess
import sys
import time
from importlib.machinery import SourceFileLoader
from pathlib import Path

HERE = Path(__file__).resolve().parent
eb = SourceFileLoader("e2e_beside", str(HERE / "e2e-beside.py")).load_module()
ENV = eb.ENV
MIB, GIB = 1 << 20, 1 << 30
ESP_T, LINUX_T = eb.ESP_T, eb.LINUX_T
MSR_T = "E3C9E316-0B5C-4DB8-817D-F92DF00215AE"
DATA_T = "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7"
WINRE_T = "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC"


STANDIN = None  # the program that stands in for a system, from --standin


def stand_in(name):
    """The program under this name (7 letters at most, as in fwsim's run.py)."""
    marker = b"FWSIM-NAME:unnamed"
    data = STANDIN.read_bytes()
    assert data.count(marker) == 1 and len(name) <= 7
    return data.replace(marker, b"FWSIM-NAME:" + name.lower().encode().ljust(7, b"."))


# where each system has its loader, inside its folder in EFI
LOADERS = {"Microsoft": "Boot/bootmgfw.efi", "ubuntu": "shimx64.efi", "fedora": "shimx64.efi"}


def who_starts(a, disk, name, vars_from=None):
    """Starts the drive in a small VM and returns the names that come up on its serial port, in order. The drive isn't changed:
    what the VM writes is thrown away."""
    firmware = argparse.Namespace(ovmf_code=a.ovmf_code, ovmf_vars=str(vars_from or a.ovmf_vars))
    disks = ["-drive", f"if=none,id=t,format=raw,file={disk},snapshot=on", "-device", "nvme,serial=OTHEROS000001,drive=t", "-nic", "none"]
    proc = eb.e2e.qemu(firmware, name, a.out, disks, False, 256, 1, "host")
    log, seen = a.out / name / "serial.log", []
    try:
        for _ in range(60):
            time.sleep(1)
            text = log.read_bytes().decode("latin-1") if log.exists() else ""
            seen = [line.split("RUN ", 1)[1].strip() for line in text.splitlines() if line.startswith("@@ RUN ")]
            if seen or proc.poll() is not None:
                break
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait()
    return seen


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
            subprocess.run(["mmd", "-i", fat, "::EFI", "::EFI/" + what[4:]], check=True, env=ENV)
            note = Path(str(path) + ".note")
            note.write_bytes(os.urandom(100000))
            subprocess.run(["mcopy", "-i", fat, str(note), f"::EFI/{what[4:]}/loader.efi"], check=True, env=ENV)
            note.unlink()
            if STANDIN:
                folder = what[4:]
                note.write_bytes(stand_in({"Microsoft": "windows"}.get(folder, folder)))
                sub, _, file = LOADERS[folder].rpartition("/")
                if sub:
                    subprocess.run(["mmd", "-i", fat, f"::EFI/{folder}/{sub}"], check=True, env=ENV)
                subprocess.run(["mmd", "-i", fat, "::EFI/BOOT"], check=True, env=ENV)
                for to in (f"EFI/{folder}/{LOADERS[folder]}", "EFI/BOOT/BOOTX64.EFI"):
                    subprocess.run(["mcopy", "-i", fat, str(note), f"::{to}"], check=True, env=ENV)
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


def delete(a, name, disk, marks):
    """marks: a piece of the label of every section to tick, and its number."""
    import secrets
    out, by = a.out, a.out / "bystander.raw"
    eb.e2e.make_bystander(by, 150)
    numbers = [n for _, n in marks]
    old = raw_entries(disk)
    stays = {i + 1: struct.unpack_from("<QQ", e, 32) for i, e in enumerate(old) if e[:16] != bytes(16) and i + 1 not in numbers}
    look = lambda: {"sector 0": eb.sha_range(disk, 0, 0), "bystander": eb.digest_whole(by), **{f"section {n}": eb.sha_range(disk, *r) for n, r in stays.items()}, **{f"entry {n}": raw_entries(disk)[n - 1].hex() for n in stays}}
    before = look()
    other = who_starts(a, disk, "other-before") if STANDIN else []
    if STANDIN and not other:
        raise SystemExit("the other system doesn't start before the installation: this run would prove nothing")
    password = "e2e-" + secrets.token_hex(5)
    run = eb.Run(a, "install", [(disk, "DELETE0000001"), (by, "BYSTANDER0001")])
    d, checks, result = run.d, {}, {}
    try:
        run.to_disk_screen()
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
        checks["nothing written before the question"] = look() == before
        d.click("Install…")
        time.sleep(2.8)
        asked = d.state()["ui"].get("dialog_drive") or {}
        if asked.get("serial") != "DELETE0000001" or sorted(asked.get("deletes") or []) != sorted(numbers) or not asked.get("asks_for_a_word"):
            raise SystemExit(f"not the question that was expected: {asked}")
        d.click("Type “delete” to go on")
        d.type("delete")
        time.sleep(1)
        run.shot("question")
        d.click("Delete and install")
        run.account(password)
        while True:
            st = d.state()
            i = st["install"]
            if i["phase"] in ("Done", "Failed", "Stopped") or run.proc.poll() is not None:
                break
            time.sleep(10)
        run.shot("end")
        result.update(phase=i["phase"], failure=i["failure"], seconds=round(i["elapsed"], 1))
        checks["installed"] = i["phase"] == "Done"
        (out / "install.log").write_text("".join(f"{l['t']:9.1f} {l['source']:9} {l['text']}\n" for l in d.call("logs", since=0)["lines"]))
        try:
            d.click("Shut down", kind="button")
            run.proc.wait(timeout=90)
        except (run.dbg.DebugError, OSError, subprocess.TimeoutExpired):
            pass
    finally:
        run.finish()
    compare = lambda when: checks.update({f"{when}: {k} as before": v == before[k] for k, v in look().items()})
    compare("installed")
    names = [e[4] for e in eb.read_table(disk)[3]]
    checks["our two partitions are there, once"] = names.count("Anathema EFI") == 1 and names.count("Anathema macOS") == 1 and "Anathema build" not in names
    vars_ = out / "firmware-vars-after-install.fd"
    vars_.write_bytes(run.nvram.read_bytes())
    if checks["installed"] and not a.skip_boot:
        try:
            eb.boot_other(a, disk, None, password, vars_)
            checks["starts to the login window"] = True
        except SystemExit as e:
            checks["starts to the login window"], result["start"] = False, str(e)
        # the other system's boot files too: macOS must not write a loader into an EFI partition that isn't its own
        compare("started")
        after_macos = a.out / "boot-vars.fd"
    else:
        after_macos = None
    if STANDIN:
        # its own path, as a firmware that knows no entries finds it: the first EFI partition's loader
        fresh = who_starts(a, disk, "other-after")
        checks[f"{other[0]} still starts"] = fresh[:1] == other[:1]
        if after_macos and after_macos.exists():
            result["the start after macos"] = who_starts(a, disk, "second-start", after_macos) or "macOS, or nothing that says its name"
    finish(a, name, {**result, "names": names, "checks": checks})


def windows(a):
    windows_like(a.out / "disk.raw", 200)
    delete(a, "windows", a.out / "disk.raw", [("Windows files, 2", 3)])


def bitlocker(a):
    windows_like(a.out / "disk.raw", 200, "bitlocker")
    delete(a, "bitlocker", a.out / "disk.raw", [("locked with BitLocker", 3)])


def two_linux(a):
    make_drive(a.out / "disk.raw", 300 * GIB, [(ESP_T, 1, 512, "EFI", "esp:ubuntu"), (LINUX_T, 513, 100_000, "first", "ext4"), (LINUX_T, 100_513, 150_000, "second", "ext4")])
    delete(a, "two-linux", a.out / "disk.raw", [("157 GB", 3)])


def full(a):
    total = 250 * 1024
    make_drive(a.out / "disk.raw", 250 * GIB, [(ESP_T, 1, 512, "EFI", "esp:fedora"), (LINUX_T, 513, 60_000, "root", "ext4"), (LINUX_T, 60_513, 70_000, "home", "ext4"), (DATA_T, 130_513, 60_000, "data", "ntfs"), (LINUX_T, 190_513, total - 190_514, "more", "ext4")])
    delete(a, "full", a.out / "disk.raw", [("73 GB", 3), ("Windows files", 4)])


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
    ap.add_argument("scenario", choices=["reasons", "windows", "bitlocker", "two-linux", "full"])
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--license-sha256", required=True)
    ap.add_argument("--port", type=int, default=17940)
    ap.add_argument("--mem", type=int, default=3000)
    ap.add_argument("--smp", type=int, default=2)
    ap.add_argument("--boot-mem", type=int, default=6144)
    ap.add_argument("--boot-smp", type=int, default=4)
    ap.add_argument("--seconds", type=int, default=900)
    ap.add_argument("--skip-boot", action="store_true")
    ap.add_argument("--standin", type=Path, help="fwsim's standin.efi: the other systems can then be started")
    ap.add_argument("--ovmf-code")
    ap.add_argument("--ovmf-vars")
    a = ap.parse_args()
    if not a.ovmf_code:
        found = next(((c, v) for c, v in eb.e2e.OVMF if os.path.exists(c) and os.path.exists(v)), None)
        if not found:
            raise SystemExit("OVMF not found")
        a.ovmf_code, a.ovmf_vars = found
    a.out = a.out.resolve()
    globals()["STANDIN"] = a.standin
    a.out.mkdir(parents=True, exist_ok=True)
    globals()[a.scenario.replace("-", "_")](a)


if __name__ == "__main__":
    sys.exit(main())
