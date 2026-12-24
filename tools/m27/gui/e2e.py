#!/usr/bin/env python3
"""A whole installation in QEMU, as a person does it, and the first start of what it installed.

    e2e.py STICK.img TARGET.raw --license-sha256 HEX --out DIR [--size-gib 200] [--mem 8192] [--smp 8]
           [--visible] [--skip-boot] [--boot-only]

Stage 1 boots the installer's USB stick image, switches its debug port on (a line in the stick copy's
anathema/cmdline.txt, with a token made for this run) and clicks through it by the labels on the screen: check,
license, drive, erase, account. It waits for "Done", saves the stage times, the peaks, the log and a screenshot of
every screen, and switches the guest off. Stage 2 boots the target disk alone, waits for the login window, types
the password and waits for the desktop, taking a screenshot every 15 seconds; then it does that a second time,
because a system that starts once and not twice is not installed.

A second drive is attached during the installation: as big as the target, a table, a file system and random data
on it, offered by the installer as a choice like the target and not chosen. Its sha256 before and after must be the
same: the installer writes to the drive that was picked and confirmed, and to no other.

--stop-test does a short run instead: it starts an installation, stops it during the download through the
two-step question, checks what the screen says and that the bystander is untouched, and ends.

The license: this script never agrees to a text nobody read. --license-sha256 is the digest of Apple's license as
the installer shows it (the License screen and `anathema-installer-debug state` print it) and says that the person
running the test has read and accepted exactly that text. Any other text on the screen stops the run.

What the two stages prove is in the files they leave in DIR: install.json, install.log, shots/*.png, boot/*.png and
boot/serial.log. "login window" and "desktop" are told from the screenshots (see `looks_like`): the desktop is there when
the Dock is. If the started system answers on ssh (Remote Login on, the installed account), it is asked instead and
the picture is the second opinion (see `guest_facts`); a new installation has Remote Login off. Look at the pictures
before saying a system works.

Needs: qemu-system-x86_64 with KVM, OVMF, mtools (to write cmdline.txt into the stick copy). The target is a sparse
file; with discard it holds about 20 GB at the end.
"""
import argparse
import importlib.util
import json
import os
import secrets
import shlex
import shutil
import socket
import subprocess
import sys
import time
from importlib.machinery import SourceFileLoader
from pathlib import Path

HERE = Path(__file__).resolve().parent
OVMF = [("/usr/share/edk2/x64/OVMF_CODE.4m.fd", "/usr/share/edk2/x64/OVMF_VARS.4m.fd"), ("/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"),
        ("/usr/share/OVMF/OVMF_CODE.fd", "/usr/share/OVMF/OVMF_VARS.fd"), ("/usr/share/edk2/ovmf/OVMF_CODE.fd", "/usr/share/edk2/ovmf/OVMF_VARS.fd")]


def client():
    loader = SourceFileLoader("anathema_installer_debug", str(HERE / "anathema-installer-debug"))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


class Qmp:
    def __init__(self, path):
        for _ in range(100):
            if os.path.exists(path):
                break
            time.sleep(0.1)
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(str(path))
        self.f = self.s.makefile("rw")
        self.f.readline()
        self.cmd("qmp_capabilities")

    def cmd(self, name, **args):
        self.f.write(json.dumps({"execute": name, "arguments": args}) + "\n")
        self.f.flush()
        while True:
            r = json.loads(self.f.readline())
            if "return" in r or "error" in r:
                return r

    def key(self, code, shift=False):
        ev = lambda k, down: self.cmd("input-send-event", events=[{"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": k}}}])
        # the modifier first and last, a moment apart: sent at the same instant, a guest can miss it
        if shift:
            ev("shift", True); time.sleep(0.06)
        ev(code, True); time.sleep(0.05); ev(code, False); time.sleep(0.05)
        if shift:
            ev("shift", False); time.sleep(0.06)

    def type(self, text):
        names = {" ": "spc", "-": "minus", "=": "equal", ".": "dot", ",": "comma", "/": "slash"}
        shifted = {"_": "minus", "+": "equal", "!": "1", "@": "2", "#": "3", "$": "4", "%": "5"}
        for ch in text:
            if ch in shifted:
                self.key(shifted[ch], True)
            else:
                self.key(names.get(ch, ch.lower()), ch.isupper())

    def click(self, x, y, width, height):
        ax = lambda v, m: int(v / m * 32767)
        self.cmd("input-send-event", events=[{"type": "abs", "data": {"axis": "x", "value": ax(x, width)}}, {"type": "abs", "data": {"axis": "y", "value": ax(y, height)}}])
        time.sleep(0.15)
        for down in (True, False):
            self.cmd("input-send-event", events=[{"type": "btn", "data": {"down": down, "button": "left"}}])
            time.sleep(0.1)

    def nudge(self, n):
        for v in (12000 + 500 * (n % 2), 14000):
            self.cmd("input-send-event", events=[{"type": "abs", "data": {"axis": k, "value": v}} for k in ("x", "y")])
            time.sleep(0.1)

    def shot(self, path, fmt="png"):
        self.cmd("screendump", filename=str(path), format=fmt)
        time.sleep(0.3)


def ppm(path):
    """(width, height, bytes) of a binary PPM as QEMU writes it."""
    d = Path(path).read_bytes()
    parts, pos = [], 0
    while len(parts) < 4:
        end = pos
        while d[end:end + 1] not in (b" ", b"\n", b"\t"):
            end += 1
        if d[pos:pos + 1] == b"#":
            end = d.index(b"\n", pos)
        else:
            parts.append(d[pos:end])
        pos = end + 1
    return int(parts[1]), int(parts[2]), d[pos:]


def looks_like(path):
    """What a screen picture shows. The colours of wallpaper, windows and menu bar say little (a dark window over the
    desktop, a black or white wallpaper that is drawn late, a login window in grey, white or black), so this looks for
    shapes: "dock" is a row of equally wide icons along the bottom, "menu_bar" is text at the left of the top rows,
    "login" is the clock and the password field in the middle with nothing beside them, "dark" is a black screen."""
    w, h, px = ppm(path)
    step = max(1, (w * h) // 20000)
    n = bright = colour = 0
    for i in range(0, w * h, step):
        r, g, b = px[3 * i], px[3 * i + 1], px[3 * i + 2]
        bright += r + g + b
        colour += max(r, g, b) - min(r, g, b)
        n += 1
    top = [px[3 * (y * w + x) + c] for y in range(4, 20, 4) for x in range(w // 4, 3 * w // 4, 16) for c in range(3)]
    grey = lambda x, y: sum(px[3 * (y * w + x):3 * (y * w + x) + 3])

    # the Dock: the edges of its icons repeat at one distance (2 to 7 % of the width); a wallpaper's do not
    period = 0
    for y in (h - 36, h - 28):
        edge = [min(200, sum(abs(px[3 * (r * w + x) + c] - px[3 * (r * w + x) + c - 3]) for r in (y - 4, y, y + 4) for c in range(3)))
                for x in range(int(w * 0.04), int(w * 0.96))]
        mean = sum(edge) / len(edge)
        edge = [e - mean for e in edge]
        power = sum(e * e for e in edge) / len(edge)
        if not power:
            continue
        low = 1
        for lag in range(int(w * 0.008), int(w * 0.07)):
            like = sum(p * q for p, q in zip(edge, edge[lag:])) / (len(edge) - lag) / power
            # neighbouring columns are always alike: what counts is how far the likeness comes back after it was gone
            low = min(low, like)
            if lag >= w * 0.018:
                period = max(period, like - low)

    # the menu bar: many columns with text in them
    band = range(8, int(w * 0.22))
    text = sum(max(c) - min(c) > 120 for c in ([grey(x, y) for y in range(6, 19)] for x in band)) / len(band)

    def rough(x0, x1, y0, y1):
        """the share of pixels that differ from the one beside them"""
        d = [abs(grey(x, y) - grey(x - 1, y)) > 24 for y in range(int(h * y0), int(h * y1), 2) for x in range(int(w * x0), int(w * x1))]
        return sum(d) / len(d)
    field, clock = rough(0.42, 0.58, 0.78, 0.93), rough(0.4, 0.6, 0.03, 0.28)
    beside = max(rough(0.05, 0.38, 0.78, 0.93), rough(0.62, 0.95, 0.78, 0.93))
    dock, menu_bar = period > 0.28, 0.2 < text < 0.9
    m = {"brightness": bright / (3 * n), "colour": colour / n, "top": sum(top) / len(top), "size": (w, h), "dock_period": period, "menu_text": text,
         "dock": dock, "menu_bar": menu_bar, "login": not dock and not menu_bar and field > 0.015 and clock > 0.025 and beside < 0.01}
    m["dark"] = m["brightness"] < 4 and not (dock or menu_bar or m["login"])
    return m


def says(m):
    """The same in a word or two, for the log."""
    if m["dock"]:
        return "desktop" if m["menu_bar"] else "desktop, no menu bar"
    return "login window" if m["login"] else "dark" if m["dark"] else "no Dock"


# the windows on the screen, asked of WindowServer; no permission is needed for owner and layer
WINDOWS_JS = """ObjC.import("CoreGraphics");
(ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(1, 0))) || []).map(w => w.kCGWindowLayer + " " + w.kCGWindowOwnerName).join("\\n")"""


def guest_facts(port, user, password_file):
    """The started system's own answer over ssh, or None if it gives none. "desktop": the user is logged in at the screen,
    the Dock and Finder have their windows up and loginwindow (login, lock screen, screen saver) covers nothing."""
    askpass = Path(password_file).with_name("askpass.sh")
    askpass.write_text(f"#!/bin/sh\ncat {shlex.quote(str(Path(password_file).resolve()))}\n")
    askpass.chmod(0o700)
    cmd = ["ssh", "-q", "-F", "none", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "-o", "ConnectTimeout=5", "-o", "PubkeyAuthentication=no",
           "-o", "NumberOfPasswordPrompts=1", "-p", str(port), f"{user}@127.0.0.1", "stat -f 'console %Su' /dev/console; osascript -l JavaScript -"]
    try:
        r = subprocess.run(cmd, input=WINDOWS_JS, capture_output=True, text=True, timeout=40, env={**os.environ, "SSH_ASKPASS": str(askpass.resolve()), "SSH_ASKPASS_REQUIRE": "force"})
    except (OSError, subprocess.TimeoutExpired):
        return None
    finally:
        askpass.unlink()
    lines = r.stdout.splitlines()
    if r.returncode or not lines or not lines[0].startswith("console "):
        return None
    windows = [(int(layer), owner) for layer, _, owner in (l.partition(" ") for l in lines[1:])]
    f = {"console": lines[0][8:], "dock": (20, "Dock") in windows, "finder": any(o == "Finder" for _, o in windows), "menu_bar": (24, "Window Server") in windows,
         "covered": any(o == "loginwindow" and layer >= 1000 for layer, o in windows)}
    f["desktop"] = f["console"] == user and f["dock"] and f["finder"] and not f["covered"]
    return f


def qemu(args, name, out, disk_args, visible, mem, smp, cpu):
    code, vars_ = args.ovmf_code, args.ovmf_vars
    nvram = out / f"{name}-vars.fd"
    shutil.copyfile(vars_, nvram)
    cmd = [os.getenv("QEMU", "qemu-system-x86_64"), "-name", f"anathema-gui-e2e-{name}", "-machine", "q35,accel=kvm" + (",sata=off" if name != "install" else ""), "-cpu", cpu,
           "-m", str(mem), "-smp", str(smp), "-vga", "std", "-display", "gtk,grab-on-hover=off" if visible else "none",
           "-drive", f"if=pflash,format=raw,readonly=on,file={code}", "-drive", f"if=pflash,format=raw,file={nvram}",
           "-qmp", f"unix:{out / (name + '-qmp.sock')},server,nowait", "-serial", f"file:{out / name / 'serial.log'}",
           "-device", "qemu-xhci,id=xhci", "-device", "usb-kbd,bus=xhci.0", "-device", "usb-tablet,bus=xhci.0", "-no-reboot"] + disk_args
    (out / name).mkdir(parents=True, exist_ok=True)
    sock = out / (name + "-qmp.sock")
    if sock.exists():
        sock.unlink()
    return subprocess.Popen(cmd)


def make_bystander(path, gib):
    """A drive somebody uses: a partition table, a FAT file system with files in it, and data further in."""
    import struct, uuid, zlib
    size = gib << 30
    sectors = size // 512
    guid = lambda t: (lambda h: h[3::-1] + h[5:3:-1] + h[7:5:-1] + h[8:])(bytes.fromhex(t.replace("-", "")))
    parts = [("C12A7328-F81F-11D2-BA4B-00A0C93EC93B", 2048, 2048 + 409600 - 1, "EFI System Partition"),
             ("EBD0A0A2-B9E5-4433-87C0-68B6B72699C7", 411648, sectors - 4096, "Data")]
    ent = bytearray(128 * 128)
    for i, (t, first, last, name) in enumerate(parts):
        struct.pack_into("<16s16sQQQ", ent, i * 128, guid(t), uuid.uuid4().bytes, first, last, 0)
        n = name.encode("utf-16-le")
        ent[i * 128 + 56:i * 128 + 56 + len(n)] = n

    def header(this, other, table):
        h = bytearray(512)
        struct.pack_into("<8sIIIIQQQQ16sQIII", h, 0, b"EFI PART", 0x10000, 92, 0, 0, this, other, 34, sectors - 34, uuid.uuid4().bytes, table, 128, 128, zlib.crc32(ent))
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
        # an NTFS boot sector's signature and data in several places of the big partition, the last megabytes included
        f.seek(411648 * 512 + 3)
        f.write(b"NTFS    ")
        for at in (411648 * 512 + (1 << 20), size // 3, size // 2, size - (64 << 20)):
            f.seek(at)
            f.write(os.urandom(4 << 20))
    env = {**os.environ, "MTOOLS_SKIP_CHECK": "1"}
    fat = f"{path}@@{2048 * 512}"
    subprocess.run(["mformat", "-i", fat, "-F", "-T", "409600", "-v", "EFI", "::"], check=True, env=env)
    subprocess.run(["mmd", "-i", fat, "::EFI", "::EFI/Microsoft"], check=True, env=env)
    note = Path(str(path) + ".note")
    note.write_bytes(os.urandom(100000))
    subprocess.run(["mcopy", "-i", fat, str(note), "::EFI/Microsoft/bootmgfw.efi"], check=True, env=env)
    note.unlink()


def digest(path):
    """sha256 of a sparse file's data, holes skipped (a hole is zeros; where the holes are is part of the digest)."""
    import hashlib
    h = hashlib.sha256()
    with open(path, "rb") as f:
        end = os.fstat(f.fileno()).st_size
        pos = 0
        while pos < end:
            try:
                data = os.lseek(f.fileno(), pos, os.SEEK_DATA)
            except OSError:
                break
            hole = os.lseek(f.fileno(), data, os.SEEK_HOLE)
            h.update(f"{data}:{hole}\n".encode())
            f.seek(data)
            left = hole - data
            while left:
                b = f.read(min(left, 8 << 20))
                if not b:
                    break
                h.update(b)
                left -= len(b)
            pos = hole
    return h.hexdigest()


def install(a, out):
    dbg = client()
    token = secrets.token_urlsafe(18)
    password = "e2e-" + secrets.token_hex(5)
    pw = out / "password"
    pw.touch(mode=0o600)
    pw.write_text(password + "\n")
    stick = out / "stick.img"
    shutil.copyfile(a.image, stick)
    line = out / "cmdline.txt"
    line.write_text(f"anathema.debug=7000,{token}\r\n")
    # the stick's one partition starts at 1 MiB (image/mkimage.py)
    subprocess.run(["mcopy", "-o", "-i", f"{stick}@@1048576", str(line), "::anathema/cmdline.txt"], check=True, env={**os.environ, "MTOOLS_SKIP_CHECK": "1"})
    line.unlink()
    with open(a.target, "xb") as f:
        f.truncate(a.size_gib << 30)
    bystander = out / "bystander.raw"
    make_bystander(bystander, a.size_gib)
    before = digest(bystander)
    port = a.port
    disks = ["-drive", f"if=none,id=stick,readonly=on,format=raw,file={stick}", "-device", "usb-storage,bus=xhci.0,drive=stick,bootindex=0",
             "-drive", f"if=none,id=target,format=raw,file={a.target},discard=unmap,detect-zeroes=unmap,cache=none,aio=native", "-device", "nvme,serial=ANATHEMAE2E01,drive=target",
             # the bystander is written to if the installer writes to it: no snapshot, no read-only flag
             "-drive", f"if=none,id=other,format=raw,file={bystander},cache=none,aio=native", "-device", "nvme,serial=BYSTANDER0001,drive=other",
             "-netdev", f"user,id=n0,hostfwd=tcp:127.0.0.1:{port}-:7000", "-device", "e1000e,netdev=n0", "-device", "virtio-rng-pci"]
    shots = out / "shots"
    shots.mkdir(exist_ok=True)
    t_power = time.monotonic()
    proc = qemu(a, "install", out, disks, a.visible, a.mem, a.smp, "host")
    result = {"ok": False, "bystander_sha256_before": before}
    try:
        d = None
        for _ in range(180):
            try:
                d = dbg.Debug("127.0.0.1", port, token)
                break
            except OSError:
                if proc.poll() is not None:
                    raise SystemExit("QEMU ended before the installer answered")
                time.sleep(1)
        if d is None:
            raise SystemExit("the installer's debug port did not answer within 3 minutes")
        result["seconds to the installer"] = round(time.monotonic() - t_power, 1)
        n = [0]

        def shot(name):
            n[0] += 1
            d.screenshot(str(shots / f"{n[0]:02d}-{name}.png"))

        st = d.wait(test=lambda s: s["network"]["phase"] == "Online" and s["network"]["apple"] == "Ok", timeout=120)
        result["versions"] = st.get("versions")
        result["translator"] = st["translator"]
        if st["translator"]["backend"] != "cranelift":
            raise SystemExit(f"the translator is not Cranelift: {st['translator']}")
        shot("welcome")
        d.click("Begin")
        d.wait(test=lambda s: s["ui"]["screen"] == "ThisPc" and s["hardware"]["done"])
        shot("check")
        d.click("Next")
        st = d.wait(test=lambda s: s["ui"]["screen"] == "Licence" and s["licence"]["status"] == "ready", timeout=120)
        shot("license")
        if st["licence"]["sha256"] != a.license_sha256.lower():
            raise SystemExit(f"the license on the screen has sha256 {st['licence']['sha256']}, not the one given: read it, and pass its digest only if you accept it")
        d.click("Agree")
        st = d.wait(test=lambda s: s["ui"]["screen"] == "Disk" and len(s["disks"]) > 0)
        usable = sorted(x["serial"] for x in st["disks"] if x["refusal"] is None)
        if usable != ["ANATHEMAE2E01", "BYSTANDER0001"]:
            raise SystemExit(f"expected the test drive and the bystander to be offered: {[(x['id'], x['serial'], x['refusal']) for x in st['disks']]}")
        if not any(x["refusal"] == "BootMedium" for x in st["disks"]):
            raise SystemExit("the installer's own stick is not recognised as its boot medium")
        # the drives are two cards with the same name (same size, same maker): the target is found by where its
        # card is, through the serial the state gives for each drive in the order they are drawn
        order = [x["serial"] for x in st["disks"]]
        cards = [w for w in d.widgets() if w["kind"] == "choice"]
        if len(cards) != len(order):
            raise SystemExit(f"{len(cards)} drive cards for {len(order)} drives")
        card = cards[order.index("ANATHEMAE2E01")]
        d.click(x=card["x"] + card["w"] / 2, y=card["y"] + 20)
        time.sleep(1)
        st = d.state()
        shot("drive")
        d.click("Install…")
        time.sleep(2.6)  # the answer that erases is not taken sooner than this
        shot("erase")
        # the question on the screen must be about the target and no other drive
        asked = d.state()["ui"].get("dialog_drive") or {}
        if asked.get("serial") != "ANATHEMAE2E01":
            raise SystemExit(f"the erase question is not about the target: {asked}")
        d.click("Erase and install")
        d.wait(test=lambda s: s["ui"]["screen"] == "Region")
        d.click("Next")
        d.wait(test=lambda s: s["ui"]["screen"] == "Account")
        d.click("Full name"); d.type("Ada Lovelace")
        d.click("Password"); d.type(password)
        d.click("Repeat password"); d.type(password)
        time.sleep(1)
        shot("account")
        d.click("Install")
        d.wait(test=lambda s: s["ui"]["screen"] == "Install")
        if a.stop_test:
            d.wait(test=lambda s: any(x["id"] == "download" and x["done"] > 200_000_000 for x in s["install"]["stages"]), timeout=300)
            d.click("Stop installing")
            time.sleep(2.6)
            shot("stop-question")
            words = " ".join(w["label"] for w in d.widgets())
            d.click("Stop", kind="button")
            st = d.wait(test=lambda s: s["install"]["phase"] == "Stopped", timeout=120)
            time.sleep(1)
            shot("stopped")
            result.update({"ok": True, "phase": "Stopped", "stop_question_buttons": [w for w in ("Keep installing", "Stop") if w in words]})
            try:
                d.click("Shut down", kind="button")
            except (dbg.DebugError, OSError):
                pass
            try:
                proc.wait(timeout=60)
            except subprocess.TimeoutExpired:
                pass
            return finish_install(a, out, result, proc, bystander, before)
        last = 0
        while True:
            st = d.state()
            i = st["install"]
            if st["ui"]["screen"] == "Done" or i["phase"] in ("Done", "Failed", "Stopped") or i["failure"]:
                break
            if time.monotonic() - last > 300:
                last = time.monotonic()
                shot("install")
            if proc.poll() is not None:
                raise SystemExit("QEMU ended during the installation")
            time.sleep(10)
        shot("end")
        log = d.call("logs", since=0)["lines"]
        (out / "install.log").write_text("".join(f"{l['t']:9.1f} {l['source']:9} {l['level']:5} {l['text']}\n" for l in log))
        if password in (out / "install.log").read_text():
            raise SystemExit("the account password is in the installer's log")
        # read again: "confirmed" is set when the core itself has said which backend it uses
        result["translator"] = st["translator"]
        result.update({"ok": i["phase"] == "Done", "phase": i["phase"], "failure": i["failure"], "seconds": round(i["elapsed"], 1), "peak_ram_mib": i["peak_ram_mib"],
                       "peak_build_area_mib": i["peak_scratch_mib"], "stages": [{k: s[k] for k in ("id", "title", "state", "secs", "done", "total", "unit")} for s in i["stages"]],
                       "user": i["user"]})
        if result["ok"]:
            time.sleep(1.5)  # a click in the first second of the page is not taken
            try:
                d.click("Shut down", kind="button")
            except (dbg.DebugError, OSError):
                pass  # it switched off before it could answer: that is the answer
            try:
                proc.wait(timeout=60)
            except subprocess.TimeoutExpired:
                pass
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait()
        (out / "install.json").write_text(json.dumps(result, indent=1) + "\n")
    return finish_install(a, out, result, proc, bystander, before)


def finish_install(a, out, result, proc, bystander, before):
    if proc.poll() is None:
        proc.terminate()
        proc.wait()
    after = digest(bystander)
    result["bystander_sha256_after"] = after
    result["bystander_untouched"] = after == before
    (out / "install.json").write_text(json.dumps(result, indent=1) + "\n")
    print(json.dumps(result, indent=1), flush=True)
    if after != before:
        raise SystemExit("THE BYSTANDER DRIVE WAS CHANGED: the installer wrote to a drive that was not chosen")
    bystander.unlink()
    if not result["ok"]:
        raise SystemExit("the installation did not finish")
    return result


def boot(a, out, name="boot"):
    password = (out / "password").read_text().strip()
    with socket.socket() as free:
        free.bind(("127.0.0.1", 0))
        ssh_port = free.getsockname()[1]
    disks = ["-drive", f"if=none,id=target,format=raw,file={a.target},discard=unmap,cache=none,aio=native", "-device", "nvme,serial=ANATHEMAE2E01,drive=target,bootindex=0",
             "-netdev", f"user,id=n0,hostfwd=tcp:127.0.0.1:{ssh_port}-:22", "-device", "e1000e,netdev=n0"]
    bdir = out / name
    bdir.mkdir(exist_ok=True)
    # the machine the project's QEMU runs use for macOS
    proc = qemu(a, name, out, disks, a.visible, a.boot_mem, a.boot_smp, os.getenv("CPU", "Haswell-noTSX,stepping=3"))
    result = {"login_window_s": None, "desktop_s": None, "menu_bar_s": None, "desktop_told_by": None}
    t0 = time.monotonic()
    try:
        q = Qmp(out / (name + "-qmp.sock"))
        frame = bdir / "frame.ppm"
        n, steady, typed = 0, 0, None
        while time.monotonic() - t0 < a.seconds and proc.poll() is None:
            time.sleep(15)
            n += 1
            t = int(time.monotonic() - t0)
            q.shot(frame, "ppm")
            m = looks_like(frame)
            q.shot(bdir / f"{n:03d}-{t}s.png")
            facts = guest_facts(ssh_port, a.user, out / "password") if typed else None
            print(f"{name} {t:5d} s  {says(m)}  brightness {m['brightness']:.0f}  dock {m['dock_period']:.2f}  menu {m['menu_text']:.2f}" + (f"  guest {facts}" if facts else ""), flush=True)
            if m["dark"]:
                # a black screen saver, or nothing drawn yet: a moved mouse ends the first (no key: Shift means a safe start)
                q.nudge(n)
            if typed is None:
                steady = steady + 1 if m["login"] else 0
                if steady >= 2:
                    result["login_window_s"] = t
                    w, h = m["size"]
                    q.click(w * 0.49, h * 0.8975, w, h)  # the password field
                    q.type(password)
                    q.key("ret")
                    typed = time.monotonic()
                continue
            if result["desktop_s"] is None and (facts["desktop"] if facts else m["dock"]):
                result.update({"desktop_s": t, "desktop_told_by": "guest" if facts else "picture", "guest": facts, "picture": says(m)})
            if result["desktop_s"] is not None:
                if m["dock"] and m["menu_bar"]:
                    result.update({"menu_bar_s": t, "picture": says(m)})
                # the menu bar can come after the Dock, or not at all: that is written down, it does not undo the desktop
                if result["menu_bar_s"] is not None or t - result["desktop_s"] >= 120:
                    time.sleep(20)
                    q.shot(bdir / "desktop.png")
                    break
        log = (bdir / "serial.log").read_bytes() if (bdir / "serial.log").exists() else b""
        result["serial"] = {"cluster_pageout": log.count(b"cluster_pageout"), "crashed": log.count(b"crashed:"), "panic": log.count(b"panic(cpu")}
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait()
        frame = bdir / "frame.ppm"
        if frame.exists():
            frame.unlink()
        (out / (name + ".json")).write_text(json.dumps(result, indent=1) + "\n")
    print(json.dumps(result, indent=1), flush=True)
    if result["desktop_s"] is None:
        raise SystemExit("the desktop was not recognised: look at the screenshots in " + str(bdir))
    return result


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("image", type=Path, help="the installer's USB stick image")
    ap.add_argument("target", type=Path, help="the disk to install to: a new sparse file")
    ap.add_argument("--license-sha256", help="the digest of the license text you have read and accept")
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--size-gib", type=int, default=200)
    ap.add_argument("--mem", type=int, default=8192)
    ap.add_argument("--smp", type=int, default=8)
    ap.add_argument("--boot-mem", type=int, default=8192)
    ap.add_argument("--boot-smp", type=int, default=4)
    ap.add_argument("--seconds", type=int, default=900, help="how long the first start may take")
    ap.add_argument("--port", type=int, default=47411, help="local port forwarded to the installer's debug port")
    ap.add_argument("--user", default="ada", help="the installed account's short name, for asking the started system over ssh")
    ap.add_argument("--visible", action="store_true", help="show the guest in a window (it takes no keyboard or mouse unless clicked)")
    ap.add_argument("--skip-boot", action="store_true")
    ap.add_argument("--stop-test", action="store_true", help="stop the installation during the download instead of finishing it")
    ap.add_argument("--boot-only", action="store_true", help="the target is already installed (DIR/password has its password)")
    ap.add_argument("--no-slot-check", action="store_true", help="start although another QEMU is running")
    ap.add_argument("--ovmf-code")
    ap.add_argument("--ovmf-vars")
    a = ap.parse_args()
    if not a.ovmf_code:
        found = next(((c, v) for c, v in OVMF if os.path.exists(c) and os.path.exists(v)), None)
        if not found:
            raise SystemExit("OVMF not found: pass --ovmf-code and --ovmf-vars")
        a.ovmf_code, a.ovmf_vars = found
    if not a.no_slot_check and subprocess.run(["pgrep", "-f", "^qemu-system"], stdout=subprocess.DEVNULL).returncode != 1:
        raise SystemExit("another QEMU is running (one VM at a time on a shared machine; --no-slot-check if you hold a slot)")
    a.out.mkdir(parents=True, exist_ok=True)
    if not a.boot_only:
        if not a.license_sha256:
            raise SystemExit("--license-sha256 is needed: see the top of this file")
        install(a, a.out)
    if not a.skip_boot and not a.stop_test:
        boot(a, a.out, "boot")
        # and once more: the first start leaves its marks (caches, settings), the second has to live with them
        boot(a, a.out, "boot2")


if __name__ == "__main__":
    main()
