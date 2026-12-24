#!/usr/bin/env python3
"""The real start menu (tools/m27/gui/chooser) and the installer's own efi.rs, on the simulator's firmware.

run.py asks which design works and uses a stand-in for the menu. This runs the program itself: every restart is a real
one, the clock is the quirk layer's, and the menu's text is read, and its keys are pressed, on the serial port.

  ./realmenu.py                    all cases, with what the person sees and whether that is what they were promised
  ./realmenu.py -c NAME[,NAME]     only these; --menu FILE runs another build of the menu; --list shows the cases
FWSIM_OVMF is the folder with OVMF_CODE_4M.fd and OVMF_VARS_4M.fd, FWSIM_WORK the work folder.
"""
import argparse, os, pathlib, re, shutil, socket, subprocess, sys, time
import run

run.OVMF = pathlib.Path(os.environ.get("FWSIM_OVMF", run.OVMF))
run.WORK = WORK = pathlib.Path(os.environ.get("FWSIM_WORK", run.WORK))
SIM = __import__("uuid").UUID("5f3a1c60-77d1-4b0e-9a43-a7a5b0c1f5e1").bytes_le
DELL = "network+uefi-last+own-anew+no-mark+clean-dead+sort-drives"
ASUS = "uefi-last+own-anew+clean-dead+capitals"

# One letter a start: a nobody touches anything; w ours from the firmware's boot menu, then nobody touches anything;
# 2 like w, and macOS is picked in our menu; 1 our menu comes up by itself and the other system is picked in it;
# e like a, and somebody presses Enter once our menu waits; 3 the same, and "without restarting" is picked by its number;
# d like 1, but the line that starts it without a restart is picked, where it is offered; o the other system from the firmware's boot menu.
# want: what has to start each time. O the other system, S the left-over one, A macOS, W our menu waiting for a person
CASES = {
    # our two PCs, as measured
    "asus": dict(quirks=ASUS, plan="aaaw2aoa", want="OOOOAOOO"),
    "asus-macos-first": dict(quirks=ASUS, first="macos", plan="aaaoa", want="AAAOA"),
    "dell-ours-on-the-first-port": dict(quirks=DELL, layout="two-ours-first", plan="aaaw2aoa", want="OOOOAOOO"),
    "dell-ours-on-the-second-port": dict(quirks=DELL, plan="aaaw2aoa", want="OOOOAOOO"),
    "dell-one-drive": dict(quirks=DELL, layout="one", plan="aaaw2aoa", want="OOOOAOOO"),
    # the drive with the menu goes first; then what can be wrong with the restart
    "by-drive": dict(quirks="by-drive", plan="aaa2a", want="OOOAO"),
    "updates-of-windows": dict(quirks="by-drive+quick", plan="aaaaaa", want="OOOOOO"),
    # without a clock the menu waits after ten restarts, whatever the counter says, until somebody picks
    "no-clock": dict(quirks="by-drive+no-clock", plan="a" * 13, want="O" * 10 + "WWW"),
    # neither clock nor counter: three restarts that nothing can tell apart, then it waits
    "stopped-clock": dict(quirks="by-drive+same-clock+count-same", plan="aaaaa", want="OOOWW"),
    "next-ignored": dict(quirks="by-drive+ignore-next", plan="a3a", want="WOW"),
    # the menu that waits there: Enter asks for a restart once more, and never starts the other system from here
    "next-ignored-enter": dict(quirks="by-drive+ignore-next", plan="aea", want="WWW"),
    # three starts that all come back: what the menu notes about such a PC is written into its flash memory once
    "next-ignored-noted-once": dict(quirks="by-drive+ignore-next", plan="aaa", want="WWW", writes=1),
    "next-ignored-slow-start": dict(quirks="by-drive+ignore-next+slow-return", plan="a", want="W"),
    "next-ignored-no-clock": dict(quirks="by-drive+ignore-next+no-clock+count-error", plan="a", want="W"),
    "next-ignored-stopped-clock": dict(quirks="by-drive+ignore-next+same-clock+count-same", plan="a", want="W"),
    # picked once, the restart comes back: with macOS as the default the first return already says so and waits
    "next-ignored-macos-first": dict(quirks="by-drive+ignore-next", first="macos", plan="a1", want="AW"),
    # this board never clears BootNext, so after one pick it starts the other system by itself: our menu is not run
    "next-kept-macos-first": dict(quirks="by-drive+keep-next", first="macos", plan="a1aa", want="AOOO"),
    # the other system's entry
    "entry-deleted": dict(quirks="by-drive", plan="aa", want="OO", spoil="entry"),
    "entry-outside-the-order": dict(quirks="by-drive", plan="aa", want="OO", spoil="unlist"),
    "entry-larger-than-1-kib": dict(quirks="by-drive", system="linux", plan="aa", want="OO", spoil="large"),
    "entries-deleted-at-every-start": dict(quirks="by-drive+drop-all+keep-asked", plan="a" * 8, want="O" * 8),
    # the board still follows BootNext to the entry it has just dropped: what was asked for starts
    "entries-deleted-even-the-one-asked-for": dict(quirks="by-drive+drop-all", plan="aa", want="OO"),
    "entry-outside-the-order-ignored": dict(quirks="by-drive+next-listed-only", plan="aa", want="OO", spoil="entry"),
    "everything-forgotten": dict(quirks="cmos+by-drive", plan="ara", want="OOO"),
    "opencore-entry-deleted": dict(quirks="by-drive", system="opencore-named", plan="aa", want="OO", spoil="entry"),
    # files and drives
    "other-drive-taken-out": dict(quirks="by-drive", plan="aa", want="WW", spoil="drive"),
    "other-drive-taken-out-macos-first": dict(quirks="by-drive", first="macos", plan="aa", want="AA", spoil="drive"),
    "fast-boot": dict(quirks="by-drive+fast-boot", plan="aa2", want="OOA"),
    "settings-gone": dict(quirks="by-drive", plan="aa", want="WW", spoil="settings-gone"),
    "settings-empty": dict(quirks="by-drive", plan="aa", want="WW", spoil="settings-empty"),
    "settings-garbage": dict(quirks="by-drive", plan="aa", want="WW", spoil="settings-garbage"),
    # an old updater's loader is where the menu was, and this board starts that file of the drive itself: macOS
    "loader-over-the-menu": dict(quirks="by-drive", plan="aa", want="AA", spoil="old-updater"),
    # two Windows boot partitions, each on its own drive. "other" is the one with Windows behind it, "stale" was left by
    # a Windows that is gone: it starts, and then shows Microsoft's error. drives: in the order of the ports. listed:
    # the boot order before we came; outside: entries it does not list; off: entries that are switched off
    **{f"two-windows-stale-{where}-{name}": dict(quirks="by-drive", plan="a1d", want="OOO", drives=order, **more)
       for where, order in {"before": ["stale", "other"], "after": ["other", "stale"]}.items()
       for name, more in {
           "right-one-listed-first": dict(listed=["other", "stale"]),
           "only-right-one-listed": dict(listed=["other"]),
           "stale-listed-first": dict(listed=["stale", "other"]),
           "only-stale-listed": dict(listed=["stale"], outside=["other"]),
           "only-stale-has-entry": dict(listed=["stale"]),
           "right-one-outside-the-order": dict(listed=[], outside=["other"]),
           "right-one-switched-off": dict(listed=["other"], off=["other"]),
           "no-entries": dict(listed=[]),
       }.items()},
    # 0.1.2 was installed on such a PC and put the left-over one first; then the next look at it
    **{f"two-windows-repair-{where}-{name}": dict(quirks="by-drive", plan="a1d", want="OOO", drives=order, before=["stale"], **more)
       for where, order in {"before": ["stale", "other"], "after": ["other", "stale"]}.items()
       for name, more in {
           "stale-listed-first": dict(listed=["stale", "other"]),
           "right-one-outside-the-order": dict(listed=["stale"], outside=["other"]),
           "only-stale-has-entry": dict(listed=["stale"]),
       }.items()},
    # both are there: one on NTFS, one on ReFS. The order says which is in use, without a question
    **{f"two-windows-refs-{where}": dict(quirks="by-drive", plan="a1d", want="OOO", drives=order, listed=["other"], behind={"other": "there", "stale": "there"})
       for where, order in {"before": ["stale", "other"], "after": ["other", "stale"]}.items()},
    # the one in use is on a partition that isn't recognised (encrypted by another program), and another Windows is
    # there: it must not be passed over in silence, whatever the order says
    **{f"two-windows-unrecognised-{where}-{name}": dict(quirks="by-drive", plan="a1d", want="OOO", drives=order, listed=listed, behind={"other": "unknown", "stale": "there"}, pick="other")
       for where, order in {"before": ["stale", "other"], "after": ["other", "stale"]}.items()
       for name, listed in {"listed-first": ["other", "stale"], "only-it-has-entry": ["other"], "no-entries": []}.items()},
    # a drive could not be read, so nothing says which Windows is gone: the installer has to ask, whatever the order says
    "two-windows-asked-right-one-listed-first": dict(quirks="by-drive", drives=["stale", "other"], listed=["other", "stale"], behind={}, pick="other", plan="a1d", want="OOO"),
    "two-windows-asked-stale-listed-first": dict(quirks="by-drive", drives=["stale", "other"], listed=["stale", "other"], behind={}, pick="other", plan="a1d", want="OOO"),
    "two-windows-asked-only-stale-has-entry": dict(quirks="by-drive", drives=["other", "stale"], listed=["stale"], behind={}, pick="other", plan="a1d", want="OOO"),
    "two-windows-asked-no-entries": dict(quirks="by-drive", drives=["other", "stale"], listed=[], behind={}, pick="other", plan="a1d", want="OOO"),
}
# A board that goes by drive starts the drive on the first port: ours goes there. With the other drive there, such a
# board starts that system by itself, our menu never runs, and a case tests nothing
for c in CASES.values():
    if "by-drive" in c["quirks"]:
        c.setdefault("layout", "two-ours-first")
run.SYSTEMS["opencore-named"] = (["EFI/OC/OpenCore.efi"], ("OpenCore", "EFI/OC/OpenCore.efi"))


def setup(menu, build):
    WORK.mkdir(parents=True, exist_ok=True)
    if build:
        run.sh("cargo", "build", "-j2", "--release", "--target", "x86_64-unknown-uefi", cwd=run.HERE / "efi")
        run.sh("cargo", "build", "-j2", cwd=run.HERE / "write")
        for f in ["layer.efi", "standin.efi"]:
            shutil.copy(run.HERE / "efi/target/x86_64-unknown-uefi/release" / f, WORK / f)
        shutil.copy(run.HERE / "write/target/debug/fwsim-write", WORK / "fwsim-install")
    shutil.copy(menu, WORK / "menu.efi")
    for d in ["drives", "pcs"]:
        shutil.rmtree(WORK / d, ignore_errors=True)
        (WORK / d).mkdir()


def set_var(vars_file, change):
    found = run.read_vars(vars_file)
    change(found)
    run.write_vars(vars_file, found)


def spoil(what, vars_file):
    """What happened to the PC's boot variables since the installation."""
    g = run.GLOBAL.bytes_le
    def change(found):
        order = found["BootOrder", g]
        n = next(n for (n, v), x in found.items() if v == g and re.fullmatch("Boot[0-9A-F]{4}", n) and run.GUID["other"] in x[4])
        rest = b"".join(order[4][i:i + 2] for i in range(0, len(order[4]), 2) if order[4][i:i + 2] != int(n[4:], 16).to_bytes(2, "little"))
        if what in ("entry", "unlist"):
            found["BootOrder", g] = (*order[:4], rest)
        if what == "entry":
            del found[n, g]
        if what == "large":
            found[n, g] = (*found[n, g][:4], found[n, g][4] + "root=/dev/mapper/system rw quiet ".encode("utf-16-le") * 20)
    set_var(vars_file, change)


def entry_of(vars_file, who):
    return next(int(n[4:], 16) for (n, v), x in run.read_vars(vars_file).items() if v == run.GLOBAL.bytes_le and re.fullmatch("Boot[0-9A-F]{4}", n) and run.GUID[who] in x[4])


class Pc:
    """One power-on after another, until the plan is through."""
    def __init__(self, name, c, vars_file, images):
        self.name, self.c, self.vars, self.images, self.out, self.writes = name, c, vars_file, images, [], 0

    def screen(self, text):
        """The menu's last screen as lines, None when it has not come up."""
        text = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "\n", text)
        at = max(text.rfind("Which system should start?"), text.rfind(" in "))
        if at < 0:
            return None
        return [l.strip() for l in text[text.rfind("\n", 0, at) + 1:].splitlines() if l.strip()]

    def play(self):
        while len(self.out) < len(self.c["plan"]):
            self.power_on()
        return self.out

    def power_on(self):
        plan = self.c["plan"]
        log, port = self.vars.with_suffix(".log"), WORK / "s"
        for f in (log, port):
            f.unlink(missing_ok=True)
        inner = plan.translate(str.maketrans("21ed3", "mkaka"))
        cmd = ["qemu-system-x86_64", "-name", "fwsim-menu", "-machine", "q35,accel=kvm", "-cpu", "host", "-m", "256", "-smp", "1",
               "-display", "none", "-vga", "none", "-nic", "none", "-monitor", "none", "-chardev", f"socket,id=s,path={port},server=on,wait=off,logfile={log}", "-serial", "chardev:s",
               "-drive", f"if=pflash,format=raw,readonly=on,file={run.OVMF}/OVMF_CODE_4M.fd", "-drive", f"if=pflash,format=raw,file={self.vars}",
               "-kernel", str(WORK / "layer.efi"), "-append", f"{self.c['quirks']} {inner} cold"]
        for i, image in enumerate(self.images):
            if image:
                cmd += ["-drive", f"if=none,id=d{i},format=raw,snapshot=on,file={image}", "-device", f"ide-hd,drive=d{i},bus=ide.{i}"]
        r = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        keys, seen, since, began = None, "", time.time(), time.time()
        try:
            while r.poll() is None:
                time.sleep(0.2)
                if keys is None and port.exists():
                    keys = socket.socket(socket.AF_UNIX)
                    try:
                        keys.connect(str(port))
                        keys.setblocking(False)
                    except OSError:
                        keys = None
                try:
                    while keys and keys.recv(65536):
                        pass
                except BlockingIOError:
                    pass
                text = log.read_text(errors="replace").replace("\r", "") if log.exists() else ""
                parts = text.split("@@ STEP ")
                if self.take(parts, done="@@ END" in text):
                    return
                if text != seen:
                    seen, since = text, time.time()
                step = len(self.out)
                if len(parts) > 1 and step < len(plan):
                    now = self.screen(parts[-1].split("@@ RESTART")[-1].split("@@ START")[-1])
                    letter, waits = plan[step], now and now[0].startswith("Which") and time.time() - since > 2
                    said = f"{step}:"
                    if now and letter in "12d" and getattr(self, "pressed", "") != said and any(l[-1] == " " or re.match(r"(> )?\d  ", l) for l in now):
                        items = [re.sub("^> ", "", l) for l in now if re.match(r"(> )?\d  ", l)]
                        here = lambda l: l.endswith(("started from here", "without restarting"))
                        direct = letter == "d" and any(map(here, items))
                        pick = next((l[0] for l in items if (here(l) if direct else (l[3:] == "macOS") == (letter == "2")) and not l.endswith("this PC")), None)
                        if pick:
                            keys.send(pick.encode())
                            self.pressed = said
                    elif waits and letter == "3" and getattr(self, "pressed", "") != said:
                        # its number where the menu waits after a return: the text console may not have the whole line yet
                        keys.send(b"3")
                        self.pressed = said
                    elif waits and letter == "e" and getattr(self, "pressed", "") != said:
                        keys.send(b"\r")
                        self.pressed = said
                    elif waits:
                        self.end(parts[-1], "W", now)
                        return
                if time.time() - since > 150 or time.time() - began > 900:
                    self.end(parts[-1], "HANGS", self.screen(parts[-1]) or [])
                    return
            text = log.read_text(errors="replace").replace("\r", "")
            if not self.take(text.split("@@ STEP "), done=True) and len(self.out) < len(plan):
                raise RuntimeError(f"{self.name}: qemu ended early: {r.stdout.read()[-300:]}")
        finally:
            r.kill()
            r.wait()
            shutil.copy(log, self.vars.with_suffix(f".{len(self.out)}.txt")) if log.exists() else None

    def take(self, parts, done):
        """The starts that are over."""
        for p in parts[1:]:
            if not p.split():
                continue  # read while it was being written
            n = int(p.split()[0])
            m = re.search(r"@@ RUN (\S+)", p)
            if n == len(self.out) and m and (done or p is not parts[-1]):
                self.writes += p.count("@@ WRITE")
                self.out.append(({"other": "O", "ours": "A", "stale": "S"}.get(m[1], m[1].upper()), p.count("@@ RESTART"), self.notes(p)))
        return done

    def notes(self, p):
        return [l for l in dict.fromkeys(l.strip() for l in re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "\n", p).splitlines()) if re.search(r"was not found|could not|does not restart|did not take", l)]

    def end(self, p, what, screen):
        """Nothing more comes: the person sees this and switches the PC off."""
        self.writes += p.count("@@ WRITE")
        self.out.append((what, p.count("@@ RESTART"), screen))
        set_var(self.vars, lambda f: [f.pop((k, SIM), None) for k in ("Pending", "Again", "Extra")])


def drives(name, c, settings):
    """The images by port, with the real menu where the installer puts it."""
    system, layout, bad = c.get("system", "windows"), c.get("layout", "two"), c.get("spoil", "")
    menu, standin = (WORK / "menu.efi").read_bytes(), "EFI/Anathema/BOOTX64.EFI"
    ours = [standin, ("EFI/Anathema/menu.efi", menu)]
    text = {"settings-empty": b"", "settings-garbage": b"\xff\xfe\0garbage"}.get(bad, settings.encode())
    if bad != "settings-gone":
        ours.append(("anathema/start.cfg", text))
    if bad == "old-updater":  # an update helper of beta1 has written its new loader over the menu
        loader = (WORK / "standin.efi").read_bytes().replace(b"FWSIM-NAME:unnamed", b"FWSIM-NAME:ours...")
        ours.append((run.FALLBACK, loader + b"anathema-xboot: " + "\\anathema\\xkernel".encode("utf-16-le")))
    else:
        ours.append((run.FALLBACK, menu))
    other = ("other", run.SYSTEMS[system][0])
    if layout == "one":
        run.drive(name, [other, ("ours", ours)])
        return [WORK / "drives" / f"{name}.img"]
    run.drive(name + "-ours", [("ours", ours)])
    if "drives" in c:
        for who in c["drives"]:
            run.drive(f"{name}-{who}", [(who, other[1])])
        return [WORK / "drives" / f"{name}-{who}.img" for who in ["ours", *c["drives"]]]
    run.drive(name + "-other", [other])
    v = [None if bad == "drive" else WORK / "drives" / f"{name}-other.img", WORK / "drives" / f"{name}-ours.img"]
    return v[::-1] if layout == "two-ours-first" else v


def play(name):
    c = CASES[name]
    system, layout = c.get("system", "windows"), c.get("layout", "two")
    v = WORK / "pcs" / f"{name}.fd"
    shutil.copy(run.OVMF / "OVMF_VARS_4M.fd", v)
    v.chmod(0o644)
    label, path = run.SYSTEMS[system][1]
    path = "\\" + path.replace("/", "\\")
    found = c.get("drives", ["other"])
    for who in reversed([*c.get("listed", ["other"]), *c.get("outside", [])]):
        run.edit(v, "system", label, path, *run.place(who, layout))
    for how, whose in ("unlist", "outside"), ("switch-off", "off"):
        for who in c.get(whose, []):
            run.edit(v, how, entry_of(v, who))
    if "drives" in c and not c["listed"]:  # a boot order has to be there: the firmware's own setup program
        run.edit(v, "setup")
    spec = lambda who: (x for w in who for x in (label, path, *run.place(w, layout)))
    if "before" in c:  # 0.1.2 was installed first, and took this one
        run.edit(v, "other", *run.place("ours", layout), *spec(c["before"]))
    os.environ["FWSIM_BEHIND"] = ",".join(c.get("behind", {"other": "there", "stale": "gone"}).get(who, "unknown") for who in found)
    os.environ.pop("FWSIM_PICK", None)
    if "pick" in c:
        os.environ["FWSIM_PICK"] = str(found.index(c["pick"]))
    settings = run.edit(v, c.get("first", "other"), *run.place("ours", layout), *spec(found)) + "\n"
    # with by-drive the PC has seen both drives, ours last: that one goes first
    if c.get("spoil") in ("entry", "unlist", "large"):
        spoil(c["spoil"], v)
    pc = Pc(name, c, v, drives(name, c, settings))
    out = pc.play()
    # entries for the other system's partition must not pile up
    found = run.read_vars(v)
    left = [n for (n, g), x in found.items() if g == run.GLOBAL.bytes_le and re.fullmatch("Boot[0-9A-F]{4}", n) and run.GUID["other"] in x[4]]
    out[-1] = (*out[-1][:2], [*out[-1][2], f"entries for the other system: {len(left)}"])
    if pc.writes != c.get("writes", pc.writes):
        out[-1] = (*out[-1][:2], [*out[-1][2], f"WROTE its note {pc.writes} times, not {c['writes']}"])
    return out


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("-c", "--cases", default=",".join(CASES))
    a.add_argument("--menu", default=run.HERE.parent / "gui/chooser/target/x86_64-unknown-uefi/release/anathema-start-menu.efi")
    a.add_argument("--no-build", action="store_true")
    a.add_argument("--list", action="store_true")
    o = a.parse_args()
    if o.list:
        return print("\n".join(f"{n:36s} {c}" for n, c in CASES.items()))
    setup(o.menu, not o.no_build)
    bad = 0
    for name in o.cases.split(","):
        c = CASES[name]
        try:
            out = play(name)
        except Exception as e:
            print(f"ERROR {name}: {e!r}", flush=True)
            bad += 1
            continue
        want = [{"W": "W"}.get(w, w) for w in c["want"]]
        ok = [x[0] for x in out] == want and not re.search(r"system: ([2-9]|\d\d)", str(out[-1][2])) and "WROTE" not in str(out[-1][2])
        # where ours is started first, the other system can only come up through a restart by our menu, or not at all
        # (keep-next: after one pick that board goes there by itself for good)
        unused = "by-drive" in c["quirks"] and "keep-next" not in c["quirks"] and any(w in "OS" and not n and l in "ae" for (w, n, _), l in zip(out, c["plan"]))
        ok = ok and not unused
        bad += not ok
        print(f"{'ok   ' if ok else 'WRONG'} {name}: plan {c['plan']}, wanted {' '.join(want)}, got {' '.join(w + (f'+{n}' if n else '') for w, n, _ in out)}", flush=True)
        for i, (_, _, said) in enumerate(out):
            if said:
                print(f"        start {i + 1}: {' / '.join(said)}", flush=True)
    print(f"{len(o.cases.split(','))} cases, {bad} not as promised")
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
