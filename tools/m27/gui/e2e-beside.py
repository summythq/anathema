#!/usr/bin/env python3
"""The parity features of the graphical installer in QEMU: install beside another system, start over, the log on the stick.

    e2e-beside.py STICK.img --out DIR beside      [--license-sha256 HEX] [--size-gib 150]
    e2e-beside.py STICK.img --out DIR stop-beside [--license-sha256 HEX]    (stop during the download, then start over)
    e2e-beside.py STICK.img --out DIR stop-whole  [--license-sha256 HEX]    (the same on a blank drive)
    e2e-beside.py STICK.img --out DIR swap-erase  [--license-sha256 HEX]    (another drive, same serial and size, plugged in after the erase question)
    e2e-beside.py STICK.img --out DIR look DISK.raw                         (open the installer, list what it offers for DISK)

It reuses the helpers of e2e.py (the debug port, the keyboard, the screenshots, the OVMF files). Never run against
real disks: every disk here is a sparse file given to QEMU.

"beside" makes a drive that holds another system (a GPT with an EFI system partition holding a boot loader file, a
Linux partition filled with data, and the rest free) and a second drive nobody may touch. It installs into the free
space, through the screens, to the Done screen, copies nothing else, and then proves from the raw files:
  - sector 0 of the drive is byte-identical
  - the first and last usable sector and the disk id of the table are unchanged
  - every old partition (the other system's EFI system partition included) is byte-identical, entry and contents
  - the second drive is byte-identical
  - the new partitions carry our names, and the install log is on the stick under logs/ without the password
then it starts the drive alone with the firmware settings the installer left (the one-time boot entry) and waits for
the macOS login window, as e2e.py does.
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
import zlib
from importlib.machinery import SourceFileLoader
from pathlib import Path

HERE = Path(__file__).resolve().parent
e2e = SourceFileLoader("e2e", str(HERE / "e2e.py")).load_module()
ENV = {**os.environ, "MTOOLS_SKIP_CHECK": "1"}
ESP_T = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B"
LINUX_T = "0FC63DAF-8483-4772-8E79-3D69D8477DE4"


def guid_bytes(t):
    h = bytes.fromhex(t.replace("-", ""))
    return h[3::-1] + h[5:3:-1] + h[7:5:-1] + h[8:]


def make_gpt(path, size, parts, disk_guid=None):
    """Writes a protective MBR and both copies of a GPT into a new sparse file. parts: (type, first, last, name)."""
    sectors = size // 512
    ent = bytearray(128 * 128)
    for i, (t, first, last, name) in enumerate(parts):
        struct.pack_into("<16s16sQQQ", ent, i * 128, guid_bytes(t), uuid.uuid4().bytes, first, last, 0)
        n = name.encode("utf-16-le")
        ent[i * 128 + 56:i * 128 + 56 + len(n)] = n
    dg = disk_guid or uuid.uuid4().bytes

    def header(this, other, table):
        h = bytearray(512)
        struct.pack_into("<8sIIIIQQQQ16sQIII", h, 0, b"EFI PART", 0x10000, 92, 0, 0, this, other, 34, sectors - 34, dg, table, 128, 128, zlib.crc32(ent))
        struct.pack_into("<I", h, 16, zlib.crc32(h[:92]))
        return bytes(h)
    mbr = bytearray(512)
    struct.pack_into("<BBBBBBBBII", mbr, 446, 0, 0, 2, 0, 0xEE, 0xFF, 0xFF, 0xFF, 1, min(sectors - 1, 0xFFFFFFFF))
    mbr[510:512] = b"\x55\xAA"
    with open(path, "xb") as f:
        f.truncate(size)
        f.write(bytes(mbr) + header(1, sectors - 1, 2) + bytes(ent))
        f.seek((sectors - 33) * 512)
        f.write(bytes(ent) + header(sectors - 1, 1, sectors - 33))


def make_other_system(path, gib):
    """A drive somebody else's PC starts from: an EFI system partition with a boot loader file, a Linux partition with
    data in it (ext4's magic number and random data in several places), and the rest free."""
    size = gib << 30
    esp = (2048, 2048 + (300 << 20) // 512 - 1)
    root = (esp[1] + 1, esp[1] + (16 << 30) // 512)
    make_gpt(path, size, [(ESP_T, *esp, "EFI System Partition"), (LINUX_T, *root, "root")])
    fat = f"{path}@@{esp[0] * 512}"
    subprocess.run(["mformat", "-i", fat, "-F", "-T", str((esp[1] - esp[0] + 1)), "-v", "OTHEROS", "::"], check=True, env=ENV)
    subprocess.run(["mmd", "-i", fat, "::EFI", "::EFI/other"], check=True, env=ENV)
    note = Path(str(path) + ".note")
    note.write_bytes(os.urandom(150000))
    subprocess.run(["mcopy", "-i", fat, str(note), "::EFI/other/loader.efi"], check=True, env=ENV)
    note.unlink()
    with open(path, "r+b") as f:
        f.seek(root[0] * 512 + 1080)
        f.write(b"\x53\xef")
        for at in (root[0] * 512 + (1 << 20), root[0] * 512 + (3 << 30), root[1] * 512 - (8 << 20)):
            f.seek(at)
            f.write(os.urandom(4 << 20))
    return [esp, root]


def sha_range(path, first_lba, last_lba):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        f.seek(first_lba * 512)
        left = (last_lba - first_lba + 1) * 512
        while left:
            b = f.read(min(left, 16 << 20))
            if not b:
                break
            h.update(b)
            left -= len(b)
    return h.hexdigest()


def read_table(path):
    """(disk guid, first usable, last usable, [(type, guid, first, last, name)]) of the front copy."""
    with open(path, "rb") as f:
        f.seek(512)
        h = f.read(92)
        dg, first_u, last_u = h[56:72], struct.unpack_from("<Q", h, 40)[0], struct.unpack_from("<Q", h, 48)[0]
        lba, n, sz = struct.unpack_from("<QII", h, 72)
        f.seek(lba * 512)
        raw = f.read(n * sz)
    out = []
    for i in range(n):
        e = raw[i * sz:(i + 1) * sz]
        if e[:16] == bytes(16):
            continue
        out.append((e[:16].hex(), e[16:32].hex(), *struct.unpack_from("<QQ", e, 32), e[56:128].decode("utf-16-le").rstrip("\0")))
    return dg.hex(), first_u, last_u, out


APFS_T = "7C3457EF-0000-11AA-AA11-00306543ECAC"


def edit_table(path, fn):
    """Rewrites both copies of the GPT of `path` after `fn(entries: bytearray)` changed the entry array."""
    with open(path, "r+b") as f:
        f.seek(0, 2)
        sectors = f.tell() // 512
        f.seek(512)
        h = bytearray(f.read(512))
        lba = struct.unpack_from("<Q", h, 72)[0]
        f.seek(lba * 512)
        ent = bytearray(f.read(128 * 128))
        fn(ent)
        crc = zlib.crc32(ent)
        for this, other, table in ((1, sectors - 1, 2), (sectors - 1, 1, sectors - 33)):
            hh = bytearray(h[:92])
            struct.pack_into("<Q", hh, 24, this)
            struct.pack_into("<Q", hh, 32, other)
            struct.pack_into("<Q", hh, 72, table)
            struct.pack_into("<I", hh, 88, crc)
            struct.pack_into("<I", hh, 16, 0)
            struct.pack_into("<I", hh, 16, zlib.crc32(hh))
            f.seek(table * 512)
            f.write(bytes(ent))
            f.seek(this * 512)
            f.write(bytes(hh) + bytes(420))


def entry_names(path):
    return [e[4] for e in read_table(path)[3]]


def craft_cut_between(path, orig_back):
    """The state a power cut leaves between the two table writes: the front copy is the new table, the back copy the old one."""
    with open(path, "r+b") as f:
        f.seek(0, 2)
        sectors = f.tell() // 512
        f.seek((sectors - 33) * 512)
        f.write(orig_back)


def craft_cut_final(path, part_offsets):
    """The state after the final table and before the loader got its name: our two partitions are an EFI system partition
    and an APFS one, there is no build partition, and the boot partition holds the loader under its waiting name."""
    def fn(ent):
        for i in range(128):
            e = ent[i * 128:(i + 1) * 128]
            if e[:16] == bytes(16):
                continue
            name = e[56:128].decode("utf-16-le").rstrip("\0")
            if name == "Anathema EFI":
                ent[i * 128:i * 128 + 16] = guid_bytes(ESP_T)
            elif name == "Anathema macOS":
                ent[i * 128:i * 128 + 16] = guid_bytes(APFS_T)
            elif name == "Anathema build":
                ent[i * 128:(i + 1) * 128] = bytes(128)
    edit_table(path, fn)
    esp = next(e for e in read_table(path)[3] if e[4] == "Anathema EFI")
    fat = f"{path}@@{esp[2] * 512}"
    size_sectors = esp[3] - esp[2] + 1
    subprocess.run(["mformat", "-i", fat, "-F", "-T", str(size_sectors), "-v", "ANATHEMA", "::"], check=True, env=ENV)
    subprocess.run(["mmd", "-i", fat, "::anathema", "::anathema/loader-pending"], check=True, env=ENV)
    note = Path(str(path) + ".note")
    note.write_bytes(os.urandom(20000))
    subprocess.run(["mcopy", "-i", fat, str(note), "::anathema/loader-pending/loader.efi"], check=True, env=ENV)
    note.unlink()


def digest_whole(path):
    return e2e.digest(Path(path))


class Run:
    """One QEMU run of the installer stick with the given drives, and a debug connection to it."""

    def __init__(self, a, name, drives, stick_writable=True, spare=()):
        self.a, self.name = a, name
        self.out = a.out
        self.dbg = e2e.client()
        self.token = secrets.token_urlsafe(18)
        self.stick = self.out / f"{name}-stick.img"
        shutil.copyfile(a.image, self.stick)
        line = self.out / "cmdline.txt"
        line.write_text(f"anathema.debug=7000,{self.token}\r\n")
        subprocess.run(["mcopy", "-o", "-i", f"{self.stick}@@1048576", str(line), "::anathema/cmdline.txt"], check=True, env=ENV)
        line.unlink()
        disks = ["-drive", f"if=none,id=stick,format=raw,file={self.stick}", "-device", "usb-storage,bus=xhci.0,drive=stick,bootindex=0"]
        for i, (file, serial, *hot) in enumerate(drives):
            disks += ["-drive", f"if=none,id=d{i},format=raw,file={file},discard=unmap,detect-zeroes=unmap,cache=none,aio=native"]
            if hot:
                # on a SCSI controller, so that QMP can unplug it and plug another drive in its place
                disks += ["-device", "virtio-scsi-pci,id=scsi0", "-device", f"scsi-hd,id=nv{i},bus=scsi0.0,serial={serial},drive=d{i}"]
            else:
                disks += ["-device", f"nvme,serial={serial},drive=d{i}"]
        for file, ident in spare:
            disks += ["-drive", f"if=none,id={ident},format=raw,file={file},discard=unmap,detect-zeroes=unmap,cache=none,aio=native"]
        disks += ["-netdev", f"user,id=n0,hostfwd=tcp:127.0.0.1:{a.port}-:7000", "-device", "e1000e,netdev=n0"]
        (self.out / name).mkdir(parents=True, exist_ok=True)
        self.proc = e2e.qemu(argparse.Namespace(ovmf_code=a.ovmf_code, ovmf_vars=a.ovmf_vars), name, self.out, disks, False, a.mem, a.smp, "host")
        self.nvram = self.out / f"{name}-vars.fd"
        self.d = None
        for _ in range(240):
            try:
                self.d = self.dbg.Debug("127.0.0.1", a.port, self.token)
                break
            except OSError:
                if self.proc.poll() is not None:
                    raise SystemExit("QEMU ended before the installer answered")
                time.sleep(1)
        if self.d is None:
            raise SystemExit("the installer's debug port did not answer")
        self.shots = self.out / f"shots-{name}"
        self.shots.mkdir(exist_ok=True)
        self.n = 0

    def shot(self, label):
        self.n += 1
        self.d.screenshot(str(self.shots / f"{self.n:02d}-{label}.png"))

    def to_disk_screen(self):
        d, a = self.d, self.a
        d.wait(test=lambda s: s["network"]["phase"] == "Online" and s["network"]["apple"] == "Ok", timeout=180)
        d.click("Begin")
        d.wait(test=lambda s: s["ui"]["screen"] == "ThisPc" and s["hardware"]["done"])
        d.click("Next")
        st = d.wait(test=lambda s: s["ui"]["screen"] == "Licence" and s["licence"]["status"] == "ready", timeout=120)
        if st["licence"]["sha256"] != a.license_sha256.lower():
            raise SystemExit(f"the licence on the screen has sha256 {st['licence']['sha256']}, not the one given")
        d.click("Agree")
        return d.wait(test=lambda s: s["ui"]["screen"] == "Disk" and len(s["disks"]) > 0)

    def pick_drive(self, serial):
        """Chooses a drive on the drive screen and leaves its card at the top, so that what belongs to it is in view: only what
        can be seen is in the installer's list of controls."""
        d = self.d
        disks = d.state()["disks"]
        gb = lambda x: f"{x['size'] / 1e12:.1f} TB".replace(".0 ", " ") if x["size"] >= 0.95e12 else f"{x['size'] / 1e9:.0f} GB"
        mine = [x for x in disks if x["serial"] == serial]
        if not mine:
            raise SystemExit(f"no drive with serial {serial}; the installer lists {[(x['id'], x['serial'], x['bus'] if 'bus' in x else None, x['refusal']) for x in disks]}")
        if [gb(x) for x in disks].count(gb(mine[0])) > 1:
            raise SystemExit(f"two drives of {gb(mine[0])}: their cards can't be told apart")
        card = lambda: next((w for w in d.widgets() if w["kind"] == "choice" and w["label"].startswith(gb(mine[0]))), None)
        d.call("input", events=[{"type": "move", "x": 700, "y": 400}])
        d.scroll(-20000)
        time.sleep(1)
        for clicked in (False, True):
            last = None
            for _ in range(60):
                w = card()
                y = w["y"] if w else None
                if y is not None and (y < 260 or y == last):
                    break
                last = y
                d.scroll(min(y - 170, 200) if y else 200)
                time.sleep(0.4)
            else:
                raise SystemExit(f"the card of the {gb(mine[0])} drive can't be brought into view")
            if not clicked:
                d.click(x=w["x"] + w["w"] / 2, y=max(w["y"], 156) + 20)
                time.sleep(1)

    def account(self, password):
        d = self.d
        d.wait(test=lambda s: s["ui"]["screen"] == "Region")
        d.click("Next")
        d.wait(test=lambda s: s["ui"]["screen"] == "Account")
        d.click("Full name"); d.type("Ada Lovelace")
        d.click("Password"); d.type(password)
        d.click("Repeat password"); d.type(password)
        time.sleep(1)
        self.shot("account")
        d.click("Install")
        d.wait(test=lambda s: s["ui"]["screen"] == "Install")

    def finish(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            self.proc.wait()


def which_system(run, mac=True):
    """With another system in the PC, "Install…" first asks which one starts. Answers it, when it is asked, and goes on to
    the last question. Returns whether it was asked."""
    d = run.d
    asked = False
    for _ in range(60):
        if d.state()["ui"]["dialog"] != "Which":
            break
        # "macOS", or "macOS. Pick … in the boot menu when you want it."
        tick = next((w for w in d.widgets() if w["kind"] == "tick" and (w["label"] == "macOS" or w["label"].startswith("macOS. Pick"))), None)
        if tick is None:
            time.sleep(1)
            continue
        asked = True
        run.shot("which")
        if mac:
            d.click(x=tick["x"] + 12, y=tick["y"] + tick["h"] / 2)
            time.sleep(0.5)
        d.click("Continue")
        time.sleep(2.8)
    return asked


def region_tick(d, word):
    return next(w for w in d.widgets() if w["kind"] in ("tick", "check", "choice", "radio") and word in w["label"])


def beside(a):
    out = a.out
    other, bystander = out / "other.raw", out / "bystander.raw"
    parts = make_other_system(other, a.size_gib)
    e2e.make_bystander(bystander, a.size_gib)
    before = {"sector0": sha_range(other, 0, 0), "parts": [sha_range(other, *p) for p in parts], "table": read_table(other),
              "bystander": digest_whole(bystander), "whole": digest_whole(other)}
    print("before:", json.dumps({k: v for k, v in before.items() if k != "table"}), flush=True)
    password = "e2e-" + secrets.token_hex(5)
    pwf = out / "password"
    pwf.touch(mode=0o600)
    pwf.write_text(password + "\n")
    run = Run(a, "install", [(other, "OTHEROS000001"), (bystander, "BYSTANDER0001")])
    d = run.d
    result = {"ok": False}
    try:
        run.to_disk_screen()
        st = d.state()
        offered = {x["serial"]: x["refusal"] for x in st["disks"]}
        result["offered"] = offered
        run.pick_drive("OTHEROS000001")
        run.shot("disk-beside")
        tick = next(w for w in d.widgets() if "empty space" in w["label"])
        d.click(x=tick["x"] + 12, y=tick["y"] + tick["h"] / 2)
        time.sleep(1)
        run.shot("disk-beside-chosen")
        d.click("Install…")
        time.sleep(2.8)
        which_system(run)
        run.shot("beside-confirm")
        asked = d.state()["ui"].get("dialog_drive") or {}
        if asked.get("serial") != "OTHEROS000001" or asked.get("deletes") != []:
            raise SystemExit(f"the beside question is not about free space on the other-system drive: {asked}")
        d.click("Install next to it")
        run.account(password)
        last = 0
        while True:
            st = d.state()
            i = st["install"]
            if st["ui"]["screen"] == "Done" or i["phase"] in ("Done", "Failed", "Stopped") or i["failure"]:
                break
            if time.monotonic() - last > 300:
                last = time.monotonic()
                run.shot("install")
            if run.proc.poll() is not None:
                raise SystemExit("QEMU ended during the installation")
            time.sleep(10)
        run.shot("done")
        log = d.call("logs", since=0)["lines"]
        (out / "install.log").write_text("".join(f"{l['t']:9.1f} {l['source']:9} {l['level']:5} {l['text']}\n" for l in log))
        result.update({"ok": i["phase"] == "Done", "phase": i["phase"], "failure": i["failure"], "seconds": round(i["elapsed"], 1)})
        if result["ok"]:
            try:
                d.click("Shut down", kind="button")
            except (run.dbg.DebugError, OSError):
                pass
            try:
                run.proc.wait(timeout=90)
            except subprocess.TimeoutExpired:
                pass
    finally:
        run.finish()
    after = {"sector0": sha_range(other, 0, 0), "parts": [sha_range(other, *p) for p in parts], "table": read_table(other), "bystander": digest_whole(bystander)}
    dg0, f0, l0, ents0 = before["table"]
    dg1, f1, l1, ents1 = after["table"]
    checks = {
        "sector 0 identical": after["sector0"] == before["sector0"],
        "disk id and usable range identical": (dg0, f0, l0) == (dg1, f1, l1),
        "old table entries identical": ents1[:2] == ents0,
        "old EFI system partition identical": after["parts"][0] == before["parts"][0],
        "old Linux partition identical": after["parts"][1] == before["parts"][1],
        "bystander identical": after["bystander"] == before["bystander"],
        "our partitions present": [e[4] for e in ents1[2:]] == ["Anathema EFI", "Anathema macOS"] or [e[4] for e in ents1[2:]] == ["Anathema EFI", "Anathema macOS", "Anathema build"],
        "nothing before or between old partitions moved": all(e1[2:4] == e0[2:4] for e0, e1 in zip(ents0, ents1)),
    }
    # the log on the stick: what is there, and no password in it
    logs = subprocess.run(["mdir", "-b", "-i", f"{run.stick}@@1048576", "::logs"], capture_output=True, text=True, env=ENV)
    names = [l.split("/")[-1] for l in logs.stdout.split() if l.lower().endswith(".log")]
    result["stick_logs"] = names
    checks["a log is on the stick"] = bool(names)
    pw_in_log = False
    for n in names:
        txt = subprocess.run(["mtype", "-i", f"{run.stick}@@1048576", f"::logs/{n}"], capture_output=True, text=True, env=ENV).stdout
        if password in txt:
            pw_in_log = True
    checks["no password in the logs"] = not pw_in_log
    result["checks"] = checks
    result["table_after"] = [e[4] + f" {e[2]}-{e[3]}" for e in ents1]
    print(json.dumps(result, indent=1), flush=True)
    (out / "beside.json").write_text(json.dumps(result, indent=1) + "\n")
    shutil.copyfile(run.nvram, out / "firmware-vars-after-install.fd")
    if not all(checks.values()) or not result["ok"]:
        raise SystemExit("BESIDE RUN FAILED: " + json.dumps({k: v for k, v in checks.items() if not v}))
    if not a.skip_boot:
        boot_other(a, other, bystander=None, password=password, vars_from=out / "firmware-vars-after-install.fd")
    # and the old system's drive once more after the first start of the new one
    final = {"parts": [sha_range(other, *p) for p in parts], "sector0": sha_range(other, 0, 0)}
    print("after the first start of macOS: old partitions identical:", final["parts"] == before["parts"], "sector 0:", final["sector0"] == before["sector0"], flush=True)
    if final["parts"] != before["parts"] or final["sector0"] != before["sector0"]:
        raise SystemExit("THE OTHER SYSTEM'S PARTITIONS CHANGED DURING macOS'S FIRST START")


def boot_other(a, disk, bystander, password, vars_from, by_entries=False):
    """Start the drive alone with the firmware settings the installer left (its BootNext is in them). `by_entries`: with the
    second drive too, and in the order the firmware's own entries say, not the one QEMU gives."""
    name = "boot"
    # e2e.qemu copies the stock OVMF_VARS over the file it names: pass our saved copy in its place
    stock = argparse.Namespace(ovmf_code=a.ovmf_code, ovmf_vars=str(vars_from))
    bdir = a.out / name
    bdir.mkdir(exist_ok=True)
    disks = ["-drive", f"if=none,id=target,format=raw,file={disk},cache=none,aio=native", "-device", "nvme,serial=OTHEROS000001,drive=target" + ("" if by_entries else ",bootindex=0"),
             "-netdev", "user,id=n0", "-device", "e1000e,netdev=n0"]
    if by_entries:
        disks += ["-drive", f"if=none,id=second,format=raw,file={bystander},cache=none,aio=native", "-device", "nvme,serial=BYSTANDER0001,drive=second"]
    proc = e2e.qemu(stock, name, a.out, disks, False, a.boot_mem, a.boot_smp, os.getenv("CPU", "Haswell-noTSX,stepping=3"))
    result = {"login_window_s": None, "desktop_s": None}
    t0 = time.monotonic()
    try:
        q = e2e.Qmp(a.out / (name + "-qmp.sock"))
        frame = bdir / "frame.ppm"
        n, steady, typed = 0, 0, None
        while time.monotonic() - t0 < a.seconds and proc.poll() is None:
            time.sleep(15)
            n += 1
            t = int(time.monotonic() - t0)
            q.shot(frame, "ppm")
            m = e2e.looks_like(frame)
            q.shot(bdir / f"{n:03d}-{t}s.png")
            print(f"{name} {t:5d} s  brightness {m['brightness']:.0f}  colour {m['colour']:.0f}  top {m['top']:.0f}", flush=True)
            if typed is None:
                steady = steady + 1 if m["login"] else 0
                if steady >= 2:
                    result["login_window_s"] = t
                    break
        log = (bdir / "serial.log").read_bytes() if (bdir / "serial.log").exists() else b""
        result["serial"] = {"cluster_pageout": log.count(b"cluster_pageout"), "crashed": log.count(b"crashed:"), "panic": log.count(b"panic(cpu")}
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait()
        (a.out / (name + ".json")).write_text(json.dumps(result, indent=1) + "\n")
    print(json.dumps(result, indent=1), flush=True)
    if result["login_window_s"] is None:
        raise SystemExit("the login window was not recognised: look at the screenshots in " + str(bdir))


def stop_then_start_over(a, whole, cut=None):
    out = a.out
    target, bystander = out / "target.raw", out / "bystander.raw"
    if whole:
        with open(target, "xb") as f:
            f.truncate(a.size_gib << 30)
        parts = []
    else:
        parts = make_other_system(target, a.size_gib)
        with open(target, "rb") as f:
            f.seek(-33 * 512, 2)
            orig_back = f.read()
    e2e.make_bystander(bystander, a.size_gib)
    before = {"sector0": sha_range(target, 0, 0), "parts": [sha_range(target, *p) for p in parts], "table": read_table(target) if parts else None, "bystander": digest_whole(bystander)}
    run = Run(a, "install", [(target, "OTHEROS000001"), (bystander, "BYSTANDER0001")])
    d = run.d
    result = {"ok": False}
    try:
        run.to_disk_screen()
        run.pick_drive("OTHEROS000001")
        if not whole:
            tick = next(w for w in d.widgets() if "empty space" in w["label"])
            d.click(x=tick["x"] + 12, y=tick["y"] + tick["h"] / 2)
            time.sleep(1)
        run.shot("drive")
        d.click("Install…")
        time.sleep(2.8)
        which_system(run)
        run.shot("question")
        d.click("Install next to it" if not whole else "Erase and install")
        run.account("e2e-" + secrets.token_hex(5))
        try:
            d.wait(test=lambda s: any(x["id"] == "download" and x["done"] > 200_000_000 for x in s["install"]["stages"]), timeout=600)
        except run.dbg.DebugError:
            st = d.state()
            run.shot("failed")
            lines = d.call("logs", since=0)["lines"]
            (out / "install.log").write_text("".join(f"{l['t']:9.1f} {l['source']:9} {l['level']:5} {l['text']}\n" for l in lines))
            raise SystemExit(f"the installation did not reach the download: phase {st['install']['phase']}, failure {st['install']['failure']}")
        d.click("Stop installing")
        time.sleep(2.8)
        run.shot("stop-question")
        d.click("Stop", kind="button")
        d.wait(test=lambda s: s["install"]["phase"] == "Stopped", timeout=180)
        time.sleep(1)
        run.shot("stopped")
        # power the guest off the way the Stopped screen does; the log goes to the stick as it does
        try:
            d.click("Shut down", kind="button")
        except (run.dbg.DebugError, OSError):
            pass
        try:
            run.proc.wait(timeout=90)
        except subprocess.TimeoutExpired:
            pass
    finally:
        run.finish()
    if cut == "between":
        craft_cut_between(target, orig_back)
        result["crafted"] = "front copy new, back copy old (a cut between the two table writes)"
    elif cut == "final":
        craft_cut_final(target, parts)
        result["crafted"] = "final types, no build partition, loader folder under its waiting name (a cut before the loader was named)"
    t1 = read_table(target)
    result["table_after_stop"] = [e[4] for e in t1[3]]
    logs = subprocess.run(["mdir", "-b", "-i", f"{run.stick}@@1048576", "::logs"], capture_output=True, text=True, env=ENV)
    result["stick_logs"] = [l.split("/")[-1] for l in logs.stdout.split() if l.lower().endswith(".log")]
    # second run: the installer must offer Start over for this drive; confirm it; the drive is then what it was
    run2 = Run(a, "startover", [(target, "OTHEROS000001"), (bystander, "BYSTANDER0001")])
    d = run2.d
    try:
        st = run2.to_disk_screen()
        run2.shot("disk-unfinished")
        d.click("Start over…")
        time.sleep(2.8)
        run2.shot("start-over-question")
        d.click("Erase it")
        d.wait(test=lambda s: s["ui"]["dialog"] == "StartOver" and any(w["label"].startswith("Done") or w["label"] == "Close" for w in d.widgets()), timeout=180)
        time.sleep(1)
        run2.shot("start-over-done")
        d.click("Close")
        time.sleep(1)
        run2.shot("disk-after")
        st = d.state()
        result["offered_after"] = [(x["serial"], x["refusal"]) for x in st["disks"]]
    finally:
        run2.finish()
    after = {"sector0": sha_range(target, 0, 0), "parts": [sha_range(target, *p) for p in parts], "table": read_table(target) if parts else None, "bystander": digest_whole(bystander)}
    checks = {"bystander identical": after["bystander"] == before["bystander"]}
    if whole:
        with open(target, "rb") as f:
            f.seek(0)
            head = f.read(2 << 20)
        checks["drive is empty again"] = head == bytes(len(head))
    else:
        checks["sector 0 identical"] = after["sector0"] == before["sector0"]
        checks["old partitions identical"] = after["parts"] == before["parts"]
        checks["old table identical"] = after["table"] == before["table"]
        checks["our partitions are gone"] = [e[4] for e in after["table"][3]] == [e[4] for e in before["table"][3]]
    checks["a log is on the stick"] = bool(result["stick_logs"])
    result["checks"] = checks
    result["ok"] = all(checks.values())
    print(json.dumps(result, indent=1), flush=True)
    (out / ("stop-whole.json" if whole else f"stop-beside{cut or ''}.json")).write_text(json.dumps(result, indent=1) + "\n")
    if not result["ok"]:
        raise SystemExit("START OVER RUN FAILED: " + json.dumps({k: v for k, v in checks.items() if not v}))


def swapped(a, whole=True):
    """Another drive in the place of the chosen one, after the question about it was shown: nothing may be written to it.
    The drive that comes in has the same serial number and size, so only the kernel's number for the drive tells them apart.
    Both are made like a drive somebody uses; Only the erase question: the installer offers free space beside another system on NVMe and SATA drives only, and only a SCSI drive can be unplugged in the guest."""
    out = a.out
    target, swapin, bystander = out / "target.raw", out / "swapin.raw", out / "bystander.raw"
    if whole:
        e2e.make_bystander(target, a.size_gib)
    else:
        make_other_system(target, a.size_gib)
    e2e.make_bystander(swapin, a.size_gib)
    e2e.make_bystander(bystander, a.size_gib)
    before = {"target": digest_whole(target), "swapin": digest_whole(swapin), "bystander": digest_whole(bystander)}
    run = Run(a, "install", [(target, "OTHEROS000001", True), (bystander, "BYSTANDER0001")], spare=[(swapin, "swp")])
    d = run.d
    result = {"ok": False, "case": "erase" if whole else "beside"}
    qmp = e2e.Qmp(out / "install-qmp.sock")
    try:
        run.to_disk_screen()
        run.pick_drive("OTHEROS000001")
        if not whole:
            tick = next((w for w in d.widgets() if "empty space" in w["label"] and w["enabled"]), None)
            if tick is not None:  # with one piece of free space the installer has chosen it already
                d.click(x=tick["x"] + 12, y=tick["y"] + tick["h"] / 2)
                time.sleep(1)
        d.click("Install…")
        time.sleep(2.8)
        which_system(run)
        run.shot("question")
        r1 = qmp.cmd("device_del", id="nv0")
        time.sleep(6)
        r2 = qmp.cmd("device_add", driver="scsi-hd", id="nv0b", bus="scsi0.0", serial="OTHEROS000001", drive="swp")
        result["qmp"] = [r1, r2]
        time.sleep(6)
        run.shot("after-swap")
        st = d.state()
        result["after_swap_disks"] = [(x["id"], x["serial"], x["size"]) for x in st["disks"]]
        result["after_swap_dialog"] = st["ui"]["dialog"]
        try:
            d.click("Erase and install" if whole else "Install next to it")
            run.account("e2e-" + secrets.token_hex(5))
            st = d.wait(test=lambda s: s["install"]["failure"] or s["install"]["phase"] in ("Failed", "Stopped", "Done"), timeout=240)
            result["install_phase"], result["install_failure"] = st["install"]["phase"], st["install"]["failure"]
            run.shot("refused")
        except (run.dbg.DebugError, SystemExit, OSError, StopIteration) as e:
            result["ended_with"] = repr(e)
            run.shot("ended")
        lines = d.call("logs", since=0)["lines"]
        result["log_tail"] = [l["text"] for l in lines][-12:]
    finally:
        run.finish()
    after = {"target": digest_whole(target), "swapin": digest_whole(swapin), "bystander": digest_whole(bystander)}
    checks = {"the drive that came in is byte identical": after["swapin"] == before["swapin"], "the bystander is byte identical": after["bystander"] == before["bystander"],
              "the drive that left is byte identical": after["target"] == before["target"]}
    result["checks"] = checks
    result["ok"] = all(checks.values())
    print(json.dumps(result, indent=1), flush=True)
    (out / f"swapped-{'erase' if whole else 'beside'}.json").write_text(json.dumps(result, indent=1) + "\n")
    if not result["ok"]:
        raise SystemExit("SWAPPED DRIVE RUN FAILED: " + json.dumps({k: v for k, v in checks.items() if not v}))


def look(a, disk):
    run = Run(a, "look", [(disk, "OTHEROS000001")])
    try:
        run.to_disk_screen()
        time.sleep(1)
        run.shot("disk")
        st = run.d.state()
        print(json.dumps([{k: x.get(k) for k in ("serial", "refusal", "size")} for x in st["disks"]], indent=1))
        print(json.dumps([w["label"] for w in run.d.widgets()], indent=1))
    finally:
        run.finish()


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("image", type=Path)
    ap.add_argument("scenario", choices=["beside", "stop-beside", "stop-whole", "cut-between", "cut-final", "look", "swap-erase"])
    ap.add_argument("disk", nargs="?", type=Path)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--license-sha256", required=True)
    ap.add_argument("--size-gib", type=int, default=150)
    ap.add_argument("--mem", type=int, default=6144)
    ap.add_argument("--smp", type=int, default=4)
    ap.add_argument("--boot-mem", type=int, default=6144)
    ap.add_argument("--boot-smp", type=int, default=4)
    ap.add_argument("--seconds", type=int, default=900)
    ap.add_argument("--port", type=int, default=47411)
    ap.add_argument("--skip-boot", action="store_true")
    ap.add_argument("--ovmf-code")
    ap.add_argument("--ovmf-vars")
    a = ap.parse_args()
    if not a.ovmf_code:
        found = next(((c, v) for c, v in e2e.OVMF if os.path.exists(c) and os.path.exists(v)), None)
        if not found:
            raise SystemExit("OVMF not found")
        a.ovmf_code, a.ovmf_vars = found
    a.out.mkdir(parents=True, exist_ok=True)
    {"beside": lambda: beside(a), "stop-beside": lambda: stop_then_start_over(a, False), "stop-whole": lambda: stop_then_start_over(a, True), "cut-between": lambda: stop_then_start_over(a, False, "between"), "cut-final": lambda: stop_then_start_over(a, False, "final"), "look": lambda: look(a, a.disk), "swap-erase": lambda: swapped(a, True)}[a.scenario]()


if __name__ == "__main__":
    main()
