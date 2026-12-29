#!/usr/bin/env python3
"""The start after macOS: the real loader, the real start menu and the real update helper on OVMF.

macOS is the loader's page where it finds no kernel, which stays up; the other system is a stand-in that stays up. A
restart is a reset of the running VM, a macOS shutdown the mark the kernel leaves in RAM and a reset, and an app request
goes through the update helper on the boot partition's own bytes (as root in a user namespace).

  ./nextstart.py --menu M.efi --loader L.efi --old-menu O.efi --helper anathema-update-helper [-c NAME,NAME]
FWSIM_WORK is the work folder; fwsim's layer.efi, standin.efi and fwsim-write are built into it.
"""
import argparse, json, os, pathlib, shutil, socket, subprocess, sys, time, uuid
import run

run.WORK = WORK = pathlib.Path(os.environ.get("FWSIM_WORK", run.WORK))
MIB = 2048
# number, first sector, sectors, partition id
PLACE = {"ours": [1, MIB, 80 * MIB, run.GUID["ours"].hex()], "other": [1, MIB, 80 * MIB, run.GUID["other"].hex()]}
WINDOWS = "\\EFI\\Microsoft\\Boot\\bootmgfw.efi"
NAME = "Windows Boot Manager on a test drive"


def sh(*cmd, **kw):
    r = subprocess.run([str(c) for c in cmd], capture_output=True, **kw)
    if r.returncode:
        raise RuntimeError(f"{' '.join(map(str, cmd))}: {r.stdout[-500:]}{r.stderr[-1500:]}")
    return r.stdout


def make_drive(image, who, files):
    with open(image, "wb") as f:
        f.truncate(96 << 20)
    part = str(uuid.UUID(bytes_le=run.GUID[who]))
    sh("sfdisk", "-q", image, input=f"label: gpt\nstart={MIB}, size={80 * MIB}, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, uuid={part}\n".encode())
    sh("mkfs.vfat", "-F", "32", "-s", "1", "--offset", str(MIB), image, str(40 * 1024))
    for path, data in files:
        put(image, path, data)


def put(image, path, data):
    at = f"{image}@@1M"
    folders = path.split("/")[:-1]
    for i in range(len(folders)):
        subprocess.run(["mmd", "-D", "s", "-i", at, "::/" + "/".join(folders[:i + 1])], capture_output=True)
    one = WORK / "one"
    one.write_bytes(data)
    sh("mcopy", "-o", "-i", at, one, f"::/{path}")


def get(image, path):
    r = subprocess.run(["mtype", "-i", f"{image}@@1M", f"::/{path}"], capture_output=True)
    return r.stdout if r.returncode == 0 else None


class Pc:
    def __init__(self, o, name, first, quirks=None):
        self.o, self.name, self.quirks = o, name, quirks
        self.dir = WORK / "next" / name
        shutil.rmtree(self.dir, ignore_errors=True)
        self.dir.mkdir(parents=True)
        self.vars = self.dir / "vars.fd"
        shutil.copy(run.OVMF / "OVMF_VARS_4M.fd", self.vars)
        self.vars.chmod(0o644)
        run.edit(self.vars, "system", "Windows Boot Manager", WINDOWS, *PLACE["other"])
        self.settings = run.edit(self.vars, first, *PLACE["ours"], "Windows Boot Manager", WINDOWS, *PLACE["other"]).replace("Windows Boot Manager on a test drive", NAME) + "\n"
        program = (WORK / "standin.efi").read_bytes().replace(b"FWSIM-NAME:unnamed", b"FWSIM-NAME:stays..")
        self.ours, self.other = self.dir / "ours.img", self.dir / "other.img"
        menu = pathlib.Path(o.menu).read_bytes()
        make_drive(self.ours, "ours", [("EFI/Anathema/menu.efi", menu), ("EFI/BOOT/BOOTX64.EFI", menu),
                                       ("EFI/Anathema/BOOTX64.EFI", pathlib.Path(o.loader).read_bytes()), ("anathema/start.cfg", self.settings.encode()),
                                       ("anathema/xargs.txt", b"-v\n")])
        make_drive(self.other, "other", [(WINDOWS[1:].replace("\\", "/"), program)])
        root = self.dir / "root"
        (root / "Library/Anathema/Updates/requests").mkdir(parents=True)
        (root / "Library/Anathema/install.json").write_text(json.dumps({"format": 1, "system": "0.2.1", "previous": {"system": "0.2.0", "components": {}}}))
        self.qemu, self.said, self.seen = None, [], 0

    # ---- the firmware's variables, between two power ons
    def number(self, who):
        import re
        return next(int(n[4:], 16) for (n, g), x in run.read_vars(self.vars).items()
                    if g == run.GLOBAL.bytes_le and re.fullmatch("Boot[0-9A-F]{4}", n) and run.GUID[who] in x[4])

    def order(self):
        o = run.read_vars(self.vars)["BootOrder", run.GLOBAL.bytes_le][4]
        return [int.from_bytes(o[i:i + 2], "little") for i in range(0, len(o), 2)]

    def pick_ours_in_boot_menu(self):
        found = run.read_vars(self.vars)
        found["BootNext", run.GLOBAL.bytes_le] = (7, 0, bytes(16), 0, self.number("ours").to_bytes(2, "little"))
        run.write_vars(self.vars, found)

    def cfg(self):
        return dict(l.split("=", 1) for l in (get(self.ours, "anathema/start.cfg") or b"").decode().splitlines() if "=" in l)

    # ---- the PC
    def on(self, drives=("other", "ours"), readonly=False):
        self.off()
        # a shared test box has one VM at a time: somebody else's goes first
        while subprocess.run(["pgrep", "-f", "^qemu-system"], capture_output=True).returncode == 0:
            time.sleep(5)
        self.log, port, self.qmp_at, self.gdb_at = self.dir / "serial.log", WORK / "s", WORK / "q", WORK / "g"
        for f in (self.log, port, self.qmp_at, self.gdb_at):
            f.unlink(missing_ok=True)
        cmd = ["qemu-system-x86_64", "-name", "fwsim-next", "-machine", "q35,accel=kvm", "-cpu", "host", "-m", "256", "-smp", "1", "-display", "none", "-vga", "none",
               "-nic", "none", "-monitor", "none", "-chardev", f"socket,id=s,path={port},server=on,wait=off,logfile={self.log}", "-serial", "chardev:s",
               "-qmp", f"unix:{self.qmp_at},server=on,wait=off", "-chardev", f"socket,id=g,path={self.gdb_at},server=on,wait=off", "-gdb", "chardev:g",
               "-drive", f"if=pflash,format=raw,readonly=on,file={run.OVMF}/OVMF_CODE_4M.fd", "-drive", f"if=pflash,format=raw,file={self.vars}"]
        if self.quirks:
            plan = ("m" if "ignore-next" in self.quirks else "a") + "a" * 30
            cmd += ["-kernel", str(WORK / "layer.efi"), "-append", f"{self.quirks} {plan} cold"]
        for i, who in enumerate(drives):
            image = self.ours if who == "ours" else self.other
            if readonly and who == "ours":
                cmd += ["-drive", f"if=none,id=d{i},format=raw,readonly=on,file={image}", "-device", f"virtio-blk-pci,drive=d{i}"]
            else:
                cmd += ["-drive", f"if=none,id=d{i},format=raw,file={image}", "-device", f"ide-hd,drive=d{i},bus=ide.{i}"]
        self.qemu = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        while not port.exists():
            time.sleep(0.05)
        self.serial = socket.socket(socket.AF_UNIX)
        self.serial.connect(str(port))
        self.serial.setblocking(False)
        self.seen = 0

    def off(self):
        if self.qemu:
            self.qemu.kill()
            self.qemu.wait()
            self.serial.close()
            self.qemu = None

    def text(self):
        import re
        try:
            while self.serial.recv(65536):
                pass
        except (BlockingIOError, OSError):
            pass
        t = self.log.read_bytes().decode(errors="replace") if self.log.exists() else ""
        return re.sub(r"\x1b\[[0-9;?=]*[A-Za-z]", "\n", t.replace("\r", ""))[self.seen:]

    def wait(self, *wanted, seconds=90):
        """Until the PC is at one of: macos, windows, waits (the menu), off, or a text on the screen."""
        began, last, since = time.time(), None, time.time()
        while time.time() - began < seconds:
            time.sleep(0.2)
            t = self.text()
            if t != last:
                last, since = t, time.time()
            state = None
            if self.qemu.poll() is not None:
                state = "off"
            elif "xkernel" in t:
                state = "macos"
            elif "@@ RUN stays" in t:
                state = "windows"
            elif t.rfind("Which system should start?") > t.rfind("Starting") and time.time() - since > 4:
                state = "waits"
            for w in wanted:
                if w not in ("macos", "windows", "waits", "off") and w in t:
                    return w
            if state:
                if state not in wanted:
                    raise AssertionError(f"wanted {' or '.join(wanted)}, got {state}: {t[-900:]!r}")
                return state
        raise AssertionError(f"wanted {' or '.join(wanted)}, got nothing: {self.text()[-900:]!r}")

    def mark(self):
        self.text()
        self.seen += len(self.text())

    def screens(self, what):
        return what in self.text()

    def restart(self):
        self.mark()
        with socket.socket(socket.AF_UNIX) as s:
            s.connect(str(self.qmp_at))
            f = s.makefile("rw")
            f.readline()
            for c in ("qmp_capabilities", "system_reset"):
                f.write(json.dumps({"execute": c}) + "\n"), f.flush(), f.readline()

    def shut_down_macos(self):
        """What the kernel leaves behind at a shutdown, and the reset it ends in."""
        data = b"ANXLOG01" + bytes(9) + b"\x01"
        with socket.socket(socket.AF_UNIX) as s:
            s.connect(str(self.gdb_at))

            def say(packet):
                s.sendall(f"${packet}#{sum(packet.encode()) % 256:02x}".encode())
                got = b""
                while b"#" not in got:
                    got += s.recv(4096)
                s.sendall(b"+")
                return got
            say("qSupported")
            # physical addresses, whatever the processor's mode
            say("qqemu.PhyMemMode") and say("Qqemu.PhyMemMode:1")
            assert b"OK" in say(f"M{0x6000000:x},{len(data):x}:{data.hex()}")
            say("D")
        self.restart()

    def key(self, k):
        self.serial.send(k.encode())

    def macos_line(self):
        import re
        self.wait("  macOS", seconds=60)
        return re.findall(r"(\d)  macOS", self.text())[-1]

    def into_macos(self):
        """Somebody picks Anathema in the PC's boot menu, then macOS."""
        self.pick_ours_in_boot_menu()
        self.on()
        self.key(self.macos_line())
        self.wait("macos")

    # ---- what the app and the helper do
    def helper(self, request=None):
        """A run of the helper, as at a start or for a request. What it publishes."""
        root, part = self.dir / "root", self.dir / "part.img"
        sh("dd", f"if={self.ours}", f"of={part}", "bs=512", f"skip={MIB}", f"count={80 * MIB}", "status=none")
        if request:
            (root / "Library/Anathema/Updates/requests/1.json").write_text(json.dumps(request))
        subprocess.run(["unshare", "-r", self.o.helper, "--root", str(root), "--esp", str(part)], capture_output=True)
        sh("dd", f"if={part}", f"of={self.ours}", "bs=512", f"seek={MIB}", "conv=notrunc", "status=none")
        said = root / "Library/Anathema/Updates/start.json"
        return json.loads(said.read_text()) if said.exists() else None

    def choose(self, choice):
        said = self.helper({"action": "start-choose", "choice": choice})
        assert said["answer"]["ok"], said
        return said

    def once(self):
        said = self.helper({"action": "start-once"})
        assert said["answer"]["ok"], said


# ---- the cases. `first`: what the installation put first, "other" or "macos"
def usual(first):
    return "windows" if first == "other" else "macos"


def plain_restart(pc, first):
    pc.into_macos()
    assert get(pc.ours, "anathema/next.txt") == b"ok\n", get(pc.ours, "anathema/next.txt")
    before = pc.order()
    pc.restart()
    pc.wait(" in 10", " in 9")
    assert pc.wait(usual(first)) and pc.order() == before
    # a start after the other system goes by the order alone: no menu where that system is first
    pc.restart()
    pc.wait(usual(first))
    assert first != "other" or not pc.screens("Which system") and not pc.screens(" in 9"), pc.text()


def shutdown_and_power_on(pc, first):
    pc.into_macos()
    pc.shut_down_macos()
    pc.wait("off")
    pc.on()
    pc.wait(" in 10", " in 9")
    pc.wait(usual(first))


def once(pc, first):
    pc.into_macos()
    assert pc.helper()["available"]
    pc.once()
    pc.restart()
    pc.wait("Press any key for the menu")
    pc.wait("windows")
    assert not pc.screens(" in 10") and "once" not in pc.cfg(), pc.text()
    pc.restart()
    pc.wait(usual(first))


def once_and_a_key(pc, first):
    pc.into_macos()
    pc.helper()
    pc.once()
    pc.restart()
    pc.wait("Press any key for the menu")
    pc.key(" ")
    pc.wait("waits")
    assert "once" not in pc.cfg()


def once_cut_off_after_clearing(pc, first):
    pc.into_macos()
    pc.helper()
    pc.once()
    pc.restart()
    pc.wait("Press any key for the menu")
    pc.off()
    assert "once" not in pc.cfg(), pc.cfg()
    pc.on()
    pc.wait(usual(first))
    assert not pc.screens("Press any key for the menu")


def once_and_shutdown(pc, first):
    pc.into_macos()
    pc.helper()
    pc.once()
    pc.shut_down_macos()
    pc.wait("off")
    assert "once" not in pc.cfg()
    pc.on()
    pc.wait(usual(first))


def want(choice):
    def case(pc, first):
        pc.into_macos()
        pc.helper()
        said = pc.choose(choice)
        already = said["want"] is None
        pc.restart()
        if choice == "ask":
            pc.wait("waits")
        else:
            pc.wait("windows" if choice == "other" else "macos")
        c, order, ours, other = pc.cfg(), pc.order(), pc.number("ours"), pc.number("other")
        assert "want" not in c and c.get("refused") != "1", c
        assert order[0] == (other if choice == "other" else ours) and {ours, other} <= set(order), (order, ours, other)
        assert c.get("starts") == choice, c
        assert pc.helper()["starts"] == choice
        if choice != "ask":
            # from now on by itself, after the chosen system and after a power on
            pc.on()
            pc.wait("windows" if choice == "other" else "macos")
        else:
            pc.on()
            pc.wait("waits")
    return case


def refused_order(pc, first):
    pc.into_macos()
    pc.helper()
    wanted = "macos" if first == "other" else "other"
    before = pc.order()
    pc.choose(wanted)
    pc.restart()
    pc.wait("windows" if first == "other" else "macos")
    c = pc.cfg()
    assert c.get("refused") == "1" and c["default"] == first and "want" not in c and pc.order() == before, (c, pc.order(), before)
    said = pc.helper()
    assert said["refused"] and said["starts"] == ("other" if first == "other" else "macos"), said


def next_ignored(pc, first):
    # this board ignores BootNext: macOS is reached through its boot menu (the first start of the plan)
    pc.on()
    pc.key(pc.macos_line())
    pc.wait("macos")
    assert get(pc.ours, "anathema/next.txt") == b"ok\n"
    for _ in range(3):
        pc.restart()
        pc.wait(usual(first), seconds=200)


def next_undeletable(pc, first):
    pc.pick_ours_in_boot_menu()
    pc.on()
    pc.key(pc.macos_line())
    pc.wait("macos")
    assert get(pc.ours, "anathema/next.txt") == b"no: switched off\n", get(pc.ours, "anathema/next.txt")


def next_never_deleted(pc, first):
    pc.pick_ours_in_boot_menu()
    pc.on()
    pc.key(pc.macos_line())
    pc.wait("macos")
    for _ in range(3):
        pc.restart()
        state = pc.wait("windows", "macos", "waits", seconds=200)
        assert state == usual(first), (state, pc.text()[-600:])


def read_only(pc, first):
    pc.into_macos()
    pc.helper()
    pc.choose("macos" if first == "other" else "other")
    pc.once()
    before, order = get(pc.ours, "anathema/start.cfg"), None
    pc.off()
    pc.pick_ours_in_boot_menu()
    order = pc.order()
    pc.on(readonly=True)
    pc.wait(" in 10", " in 9")
    pc.wait(usual(first))
    assert get(pc.ours, "anathema/start.cfg") == before and pc.order() == order and not pc.screens("Press any key"), pc.text()


def old_menu_ignores_the_new_lines(pc, first):
    pc.into_macos()
    pc.helper()
    pc.choose("macos" if first == "other" else "other")
    pc.once()
    lines = get(pc.ours, "anathema/start.cfg")
    old = pathlib.Path(pc.o.old_menu).read_bytes()
    put(pc.ours, "EFI/Anathema/menu.efi", old)
    put(pc.ours, "EFI/BOOT/BOOTX64.EFI", old)
    order = pc.order()
    pc.restart()
    pc.wait(" in 10", " in 9")
    pc.wait(usual(first))
    assert get(pc.ours, "anathema/start.cfg") == lines and pc.order() == order
    assert pc.helper()["available"] is False


def with_an_old_menu_nothing_changes(pc, first):
    put(pc.ours, "EFI/Anathema/menu.efi", pathlib.Path(pc.o.old_menu).read_bytes())
    pc.into_macos()
    assert get(pc.ours, "anathema/next.txt").startswith(b"no: the start menu is older"), get(pc.ours, "anathema/next.txt")
    pc.restart()
    pc.wait(usual(first))
    assert first != "other" or not pc.screens(" in 9")


def unknown_settings(pc, first):
    text = (pc.settings + "newer=1\n").encode()
    put(pc.ours, "anathema/start.cfg", text)
    pc.into_macos()
    assert pc.helper()["available"] is False if pc.helper() else True
    pc.restart()
    pc.wait(usual(first))
    assert get(pc.ours, "anathema/start.cfg") == text


def switched_off(pc, first):
    put(pc.ours, "anathema/start.cfg", (pc.settings + "next=off\n").encode())
    pc.into_macos()
    assert get(pc.ours, "anathema/next.txt") == b"no: switched off\n"
    pc.restart()
    pc.wait(usual(first))
    assert first != "other" or not pc.screens(" in 9")


def macos_drive_removed(pc, first):
    pc.into_macos()
    pc.off()
    pc.on(drives=("other",))
    pc.wait("windows")


def other_drive_removed(pc, first):
    pc.into_macos()
    pc.off()
    pc.pick_ours_in_boot_menu()
    pc.on(drives=("ours",))
    pc.wait("macos")
    assert get(pc.ours, "anathema/next.txt") == b"no: the other system is not in this PC\n", get(pc.ours, "anathema/next.txt")


def undo_restarts_end_in_macos(pc, first):
    """A real undo of an update by the helper: its restarts have to come up in macOS, whatever is first."""
    pc.into_macos()
    pc.helper()
    if first == "macos":
        pc.choose("ask")
        pc.restart()
        pc.wait("waits")
        pc.key(pc.macos_line())
        pc.wait("macos")
        assert pc.cfg().get("ask") == "1"
    put(pc.ours, "anathema/xargs.txt.prev", b"-v old\n")
    (pc.dir / "root/Library/Anathema/Updates/applied.json").write_text(json.dumps({"version": "0.2.1", "targets": ["anathema/xargs.txt"]}))
    order = pc.order()
    pc.helper({"action": "rollback"})
    status = json.loads((pc.dir / "root/Library/Anathema/Updates/status.json").read_text())
    assert status["state"] == "rolled-back", status
    assert pc.cfg()["default"] == "macos" and pc.cfg().get("ask") != "1", pc.cfg()
    # asked for before the restart: the next run of the helper answers it while the undo is still under way
    (pc.dir / "root/Library/Anathema/Updates/requests/2.json").write_text(json.dumps({"action": "start-choose", "choice": "other"}))
    pc.restart()
    pc.wait("macos")
    assert pc.order() == order
    said = pc.helper()
    assert said["answer"]["message"].startswith("An update is being installed"), said
    pc.helper()
    c = pc.cfg()
    assert c["default"] == first and (c.get("ask") == "1") == (first == "macos") and "want" not in c, c
    assert not (pc.dir / "root/Library/Anathema/Updates/other-first").exists()


CASES = {f.__name__: f for f in [plain_restart, shutdown_and_power_on, once, once_and_a_key, once_cut_off_after_clearing, once_and_shutdown,
                                 read_only, old_menu_ignores_the_new_lines, with_an_old_menu_nothing_changes, unknown_settings, switched_off,
                                 macos_drive_removed, other_drive_removed, undo_restarts_end_in_macos]}
CASES |= {f"want_{c}": want(c) for c in ("macos", "other", "ask")}
# the quirk layer as the firmware: a board that keeps its order, ignores BootNext, or never deletes it
QUIRKS = {"refused_order": ("keep-order", refused_order), "next_ignored": ("ignore-next", next_ignored), "next_never_deleted": ("keep-next", next_never_deleted),
          "next_undeletable": ("keep-next+holds-next", next_undeletable)}


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for n in ("menu", "loader", "old-menu", "helper"):
        a.add_argument(f"--{n}", required=True)
    a.add_argument("-c", "--cases", default=",".join([*CASES, *QUIRKS]))
    a.add_argument("--first", default="other,macos")
    a.add_argument("--no-build", action="store_true")
    o = a.parse_args()
    (WORK / "next").mkdir(parents=True, exist_ok=True)
    if not o.no_build:
        run.sh("cargo", "build", "-j4", "--release", "--target", "x86_64-unknown-uefi", cwd=run.HERE / "efi")
        run.sh("cargo", "build", "-j4", cwd=run.HERE / "write")
    target = pathlib.Path(os.environ.get("FWSIM_EFI_TARGET", run.HERE / "efi/target"))
    for f in ["layer.efi", "standin.efi"]:
        shutil.copy(target / "x86_64-unknown-uefi/release" / f, WORK / f)
    shutil.copy(pathlib.Path(os.environ.get("FWSIM_WRITE_TARGET", run.HERE / "write/target")) / "debug/fwsim-write", WORK / "fwsim-install")
    bad = 0
    for name in o.cases.split(","):
        quirks, case = QUIRKS.get(name, (None, CASES.get(name)))
        for first in o.first.split(","):
            pc, began = Pc(o, f"{name}-{first}", first, quirks), time.time()
            try:
                case(pc, first)
                print(f"ok    {name}, {first} first ({time.time() - began:.0f} s)", flush=True)
            except Exception as e:
                bad += 1
                print(f"WRONG {name}, {first} first: {type(e).__name__}: {str(e)[:1500]}", flush=True)
            finally:
                pc.off()
    print(f"{bad} not as promised")
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
