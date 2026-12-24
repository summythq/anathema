#!/usr/bin/env python3
"""Runs the installer's boot entry designs against simulated firmware. See README.md.

  ./run.py                     everything (needs qemu, OVMF, mtools, dosfstools and rust with x86_64-unknown-uefi)
  ./run.py -d beta1 -q book    only these designs and quirk profiles (comma separated), also -p for PCs
  ./run.py --cold              real restarts between the starts instead of returning to the quirk layer
"""
import argparse, collections, concurrent.futures, contextlib, fcntl, itertools, json, os, pathlib, re, shutil, socket as sockets, struct, subprocess, sys, tempfile, threading, time, uuid, zlib

HERE = pathlib.Path(__file__).resolve().parent
WORK = HERE / "work"
os.environ["PATH"] += ":/usr/sbin"  # mkfs.vfat on Debian
OVMF = pathlib.Path("/usr/share/OVMF")
MEMORY_MB = 256
VMS = 2

# ---- quirk profiles: name -> (quirks of the layer, what it stands for). Sources are in README.md.
PROFILES = {
    "book": ("book", "by the book"),
    "uefi-last": ("uefi-last", "adds UEFI OS last"),
    "uefi-first": ("uefi-first", "adds UEFI OS first"),
    "uefi-double-last": ("uefi-last+uefi-double", "adds UEFI OS last, also beside an entry for the same file"),
    "uefi-double-first": ("uefi-first+uefi-double", "adds UEFI OS first, also beside an entry for the same file"),
    "new-first": ("new-first", "a new named entry goes first"),
    "new-drive-first": ("new-drive-first", "AMI: order made anew once when a drive is new, that drive first"),
    "setup-order": ("setup-order", "AMI: order made anew at every start from the setup's drive list, newest drive first"),
    "by-drive": ("by-drive", "ignores BootOrder, newest drive first"),
    "ignore-named": ("ignore-named", "starts only the Microsoft and fallback paths"),
    "drop-named": ("drop-named", "deletes named entries it didn't make"),
    "deactivate-named": ("deactivate-named", "switches off named entries it doesn't know"),
    "prune-unlisted": ("prune-unlisted", "deletes entries that aren't in BootOrder"),
    "keep-next": ("keep-next", "never clears BootNext"),
    "ignore-next": ("ignore-next", "ignores BootNext, but clears it"),
    "next-listed-only": ("next-listed-only", "ignores BootNext for entries that aren't in BootOrder"),
    "f12-default": ("f12-default", "Gigabyte: a system chosen in the boot menu three times becomes the default"),
    "asus-415": ("uefi-last+own-anew+clean-dead+capitals", "AMI BIOS 415 of an ASUS laptop, as measured"),
    "asus-415+self-first": ("uefi-last+own-anew+clean-dead+capitals+self-first", ""),
    "dell-a14": ("uefi-last+no-mark+clean-dead+sort-drives", "Dell XPS 8700, BIOS A14: sorts BootOrder by kind of device at every start, as measured"),
    # the start menu's guard against loops needs a clock: where it comes up at every start, and with BootNext ignored
    "by-drive+no-clock": ("by-drive+no-clock", "and the PC's clock gives no time"),
    "by-drive+same-clock": ("by-drive+same-clock", "and it gives the same time at every start"),
    "by-drive+ignore-next+no-clock": ("by-drive+ignore-next+no-clock", ""),
    "by-drive+ignore-next+same-clock": ("by-drive+ignore-next+same-clock", ""),
    # not a quirk but a PC: BootOrder names an entry that is gone. fwsim-install puts it there before the installation
    "stale-first": ("book", "a dead number first in BootOrder"),
    "stale-middle": ("book", "a dead number between two entries"),
    "stale-last": ("book", "a dead number last"),
    "stale-two-low": ("book", "two dead numbers: the lower one first, the higher one last"),
    "stale-two-high": ("book", "two dead numbers: the higher one first, the lower one last"),
    "stale-two-front": ("book", "two dead numbers, both ahead of the other system"),
    "stale-two-low+self-first": ("self-first", ""),
    "stale-two-high+self-first": ("self-first", ""),
    "stale-two-front+self-first": ("self-first", ""),
    "stale-first+self-first": ("self-first", ""),
    "stale-middle+self-first": ("self-first", ""),
    "stale-last+self-first": ("self-first", ""),
    "cmos": ("cmos", "forgets everything before the third start"),
    "self-first": ("self-first", "the other system puts itself first when it starts"),
    "new-first+self-first": ("new-first+self-first", ""),
    "new-drive-first+self-first": ("new-drive-first+self-first", "the AMI sequence supposed for npcplayz"),
    "setup-order+self-first": ("setup-order+self-first", ""),
    "by-drive+self-first": ("by-drive+self-first", ""),
    "by-drive+ignore-next": ("by-drive+ignore-next", ""),
    "drop-named+ignore-next": ("drop-named+ignore-next", ""),
    "cmos+ignore-next": ("cmos+ignore-next", ""),
}

# The start menu's guard against loops, on firmware that starts ours first every time: what happens to BootNext, what
# the boot counter (GetNextMonotonicCount) says, and what the clock says. `-q guard` runs all of them.
GUARD = {}
for next_, a in {"works": "", "deleted": "+ignore-next", "left": "+ignore-next+keep-next"}.items():
    for counter, b in {"real": "", "same": "+count-same", "error": "+count-error", "zero": "+count-zero", "warm": "+count-warm", "double": "+count-double"}.items():
        for clock, c in {"good": "", "none": "+no-clock", "slow": "+slow-return", "stuck": "+same-clock", "power": "+power-clock"}.items():
            GUARD[f"guard-{next_}-{counter}-{clock}"] = ("by-drive" + a + b + c, "")

# A healthy PC whose clock gives no time, 24 starts in a row with nobody there. When the menu waits, somebody takes the
# other system. `-q long`
LONG = {
    "long-real": ("by-drive+no-clock", ""),
    "long-same": ("by-drive+no-clock+count-same", ""),
    "long-error": ("by-drive+no-clock+count-error", ""),
}

# ---- designs: name -> path of our loader on the drive (what is written to the firmware is in install/src/main.rs)
FALLBACK, OWN = "EFI/BOOT/BOOTX64.EFI", "EFI/Anathema/BOOTX64.EFI"
DESIGNS = {
    "beta1": [FALLBACK],       # fallback file, named entry last, BootNext once
    "named-last": [OWN],       # no fallback file, named entry last
    "unlisted": [OWN],         # no fallback file, an entry that isn't in BootOrder
    "file-only": [FALLBACK],   # fallback file, no entry
    "nothing": [OWN],          # neither
    "no-next": [FALLBACK],     # beta1 without BootNext
    "menu": [FALLBACK, "menu"],  # beta1 without BootNext, and the file is a menu that hands over to the other system
}

MENUS = ["menu", "menu-ok", "menu-nf"]  # stand-ins other than "ours", see standin.rs

# The real start menu, when its file is in work/ (see README.md). Its settings depend on the other system: `designed`.
START = {"start-other": "other", "start-macos": "macos"}
DESIGNS |= {d: [d] for d in START}

# ---- other systems: name -> (files, label and path of its entry)
MS = "EFI/Microsoft/Boot/bootmgfw.efi"
SYSTEMS = {
    "windows": ([MS], ("Windows Boot Manager", MS)),
    "opencore": ([FALLBACK], None),
    "linux": (["EFI/debian/shimx64.efi", FALLBACK], ("debian", "EFI/debian/shimx64.efi")),
}
# one drive; two drives with the other system on the first port; two drives with ours on the first port
LAYOUTS = ["one", "two", "two-ours-first"]

SECTOR, MIB = 512, 2048
ESP_TYPE = uuid.UUID("c12a7328-f81f-11d2-ba4b-00a0c93ec93b").bytes_le
FIRST = {"other": 1 * MIB, "stale": 1 * MIB, "ours": 10 * MIB, "tahoe": 10 * MIB}
SIZE = 8 * MIB
GUID = {"other": uuid.UUID(int=0x11111111111141118111111111111111).bytes_le, "stale": uuid.UUID(int=0x55555555555545558555555555555555).bytes_le, "ours": uuid.UUID(int=0x22222222222242228222222222222222).bytes_le, "tahoe": uuid.UUID(int=0x44444444444444448444444444444444).bytes_le}


def sh(*cmd, **kw):
    r = subprocess.run([str(c) for c in cmd], capture_output=True, text=True, **kw)
    if r.returncode:
        sys.exit(f"{' '.join(map(str, cmd))}\n{r.stdout[-2000:]}{r.stderr[-4000:]}")
    return r.stdout


# ---- drives

def drive(name, systems):
    """A small GPT drive with a FAT partition for each (who, files) of `systems`. Made once, never written to. A file
    is a path where that system's stand-in goes, or a path and its content."""
    out = WORK / "drives" / f"{name}.img"
    total = 19 * MIB
    parts, blobs = b"", []
    for who, files in systems:
        parts += ESP_TYPE + GUID[who] + struct.pack("<QQQ", FIRST[who], FIRST[who] + SIZE - 1, 0) + "EFI".encode("utf-16-le").ljust(72, b"\0")
        fat = out.with_suffix(f".{who}.fat")
        fat.unlink(missing_ok=True)
        sh("mkfs.vfat", "-n", who.upper(), "-C", fat, SIZE // 2)
        program = (WORK / "standin.efi").read_bytes()
        marker = b"FWSIM-NAME:unnamed"
        assert program.count(marker) == 1
        exe = fat.with_suffix(".efi")
        stand_in = next((f for f in files if f in MENUS), who)
        exe.write_bytes(program.replace(marker, b"FWSIM-NAME:" + stand_in.encode().ljust(7, b".")))
        made = set()
        for f in [f for f in files if f not in MENUS and f not in START]:
            f, content = (f, exe.read_bytes()) if isinstance(f, str) else f
            for parent in list(reversed(pathlib.PurePosixPath(f).parents))[1:]:
                if parent not in made:
                    sh("mmd", "-i", fat, f"::/{parent}")
                    made.add(parent)
            one = fat.with_suffix(".file")
            one.write_bytes(content)
            sh("mcopy", "-i", fat, one, f"::/{f}")
            one.unlink()
        blobs.append((FIRST[who], fat.read_bytes()))
        fat.unlink(), exe.unlink()
    parts = parts.ljust(128 * 128, b"\0")

    def header(here, other, table):
        def h(crc):
            return struct.pack("<8sIIIIQQQQ16sQIII", b"EFI PART", 0x10000, 92, crc, 0, here, other, 34, total - 34, uuid.uuid5(uuid.NAMESPACE_OID, name).bytes_le, table, 128, 128, zlib.crc32(parts))
        return h(zlib.crc32(h(0))).ljust(SECTOR, b"\0")

    with open(out, "wb") as f:
        f.truncate(total * SECTOR)
        f.seek(446), f.write(struct.pack("<B3sB3sII", 0, b"\0\2\0", 0xEE, b"\xff\xff\xff", 1, total - 1))
        f.seek(510), f.write(b"\x55\xaa" + header(1, total - 1, 2) + parts)
        f.seek((total - 33) * SECTOR), f.write(parts + header(total - 1, 1, total - 33))
        for at, blob in blobs:
            f.seek(at * SECTOR), f.write(blob)


def designed(design, system):
    """The files on our partition."""
    if design not in START:
        return DESIGNS[design]
    label, path = system if isinstance(system, tuple) else other_loader(system)
    settings = f"default={START[design]}\nname={label}\npart={GUID['other'].hex()}\npath={path}\n"
    menu, hide = (WORK / "anathema-start-menu.efi").read_bytes(), b"Disabled"
    return [design, OWN, (FALLBACK, menu), ("EFI/Anathema/menu.efi", menu), ("EFI/BOOT/.contentVisibility", hide),
            ("EFI/Anathema/.contentVisibility", hide), ("anathema/start.cfg", settings.encode())]


def other_loader(system):
    label, path = SYSTEMS[system][1] or ("OpenCore", FALLBACK)
    return label, "\\" + path.replace("/", "\\")


def drives(system, layout, ours):
    """The drive images of a PC by port. `ours`: the files of our partition, None before the installation."""
    files, tag = SYSTEMS[system][0], "none" if ours is None else f"{ours[0]}-{system}" if ours[0] in START else "menu" if "menu" in ours else ours[0].split("/")[1].lower()
    if layout == "one":
        name, wanted = [f"one-{system}-{tag}"], [[("other", files)] + ([("ours", ours)] if ours else [])]
    else:
        name, wanted = [f"other-{system}", f"ours-{tag}"], [[("other", files)], [("ours", ours)] if ours else []]
        if layout == "two-ours-first":
            name.reverse(), wanted.reverse()
    for n, w in zip(name, wanted):
        if not (WORK / "drives" / f"{n}.img").exists():
            drive(n, w)
    return [WORK / "drives" / f"{n}.img" for n in name]


# ---- the variable store in OVMF_VARS: a firmware volume header, a store header, then the variables

GLOBAL = uuid.UUID("8be4df61-93ca-11d2-aa0d-00e098032b8c")
HEAD = struct.Struct("<HBBIQ16sIII16s")


def store(raw):
    start = struct.unpack_from("<H", raw, 48)[0]  # HeaderLength of the firmware volume
    assert raw[start:start + 16] == uuid.UUID("aaf32c78-947b-439a-a180-2e144ec37792").bytes_le, "not an OVMF variable store"
    return start + 28, start + struct.unpack_from("<I", raw, start + 16)[0]


def read_vars(path):
    raw = path.read_bytes()
    at, end = store(raw)
    found = {}
    while at + HEAD.size <= end:
        magic, state, _, attributes, count, stamp, key, name_len, data_len, vendor = HEAD.unpack_from(raw, at)
        if magic != 0x55AA:
            break
        name = raw[at + HEAD.size:at + HEAD.size + name_len].decode("utf-16-le").rstrip("\0")
        data = raw[at + HEAD.size + name_len:at + HEAD.size + name_len + data_len]
        if state in (0x3F, 0x3E):
            found[name, vendor] = (attributes, count, stamp, key, data)
        at = (at + HEAD.size + name_len + data_len + 3) & ~3
    return found


def write_vars(path, found):
    raw = bytearray(path.read_bytes())
    at, end = store(raw)
    body = b""
    for (name, vendor), (attributes, count, stamp, key, data) in found.items():
        n = (name + "\0").encode("utf-16-le")
        v = HEAD.pack(0x55AA, 0x3F, 0, attributes, count, stamp, key, len(n), len(data), vendor) + n + data
        body += v.ljust((len(v) + 3) & ~3, b"\xff")
    raw[at:end] = body.ljust(end - at, b"\xff")
    path.write_bytes(raw)


def edit(vars_file, *args):
    """Lets fwsim-install change the boot variables, in a folder like Linux's efivarfs."""
    folder = vars_file.with_suffix(".efivars")
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir()
    found = read_vars(vars_file)
    boot = {k: v for k, v in found.items() if k[1] == GLOBAL.bytes_le and k[0].startswith("Boot")}
    for (name, _), v in boot.items():
        (folder / f"{name}-{GLOBAL}").write_bytes(struct.pack("<I", v[0]) + v[4])
    said = sh(WORK / "fwsim-install", args[0], folder, *args[1:])
    for k in boot:
        del found[k]
    for f in sorted(folder.iterdir()):
        b = f.read_bytes()
        found[f.name.split("-")[0], GLOBAL.bytes_le] = (struct.unpack("<I", b[:4])[0], 0, bytes(16), 0, b[4:])
    write_vars(vars_file, found)
    shutil.rmtree(folder)
    return said.strip()


def place(who, layout):
    number = 2 if who == "ours" and layout == "one" else 1
    return [number, FIRST[who], SIZE, GUID[who].hex()]


# ---- the PC

def available_mb():
    return int(next(l for l in open("/proc/meminfo") if l.startswith("MemAvailable")).split()[1]) // 1024


@contextlib.contextmanager
def slot():
    """One of the VMS places on this machine, shared with runs in other folders."""
    while True:
        for n in range(VMS):
            with open(os.open(pathlib.Path(tempfile.gettempdir()) / f"fwsim-slot{n}", os.O_CREAT | os.O_RDWR, 0o666)) as f:
                try:
                    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except BlockingIOError:
                    continue
                while available_mb() < 600:
                    time.sleep(5)
                yield
                return
        time.sleep(0.1)


class Slow(RuntimeError):
    pass


def start(vars_file, *args, **kw):
    """Up to three times when the time runs out: on a busy machine that says nothing."""
    before = vars_file.read_bytes()
    for left in (2, 1, 0):
        try:
            with slot():
                return vm(vars_file, *args, **kw)
        except Slow:
            if not left:
                raise
            vars_file.write_bytes(before)


def vm(vars_file, images, quirks, plan, cold, watch=None, seconds=300):
    """One VM: the quirk layer goes through the plan. Returns the lines it said. `watch` is called with the serial
    log and the monitor's socket while the VM runs."""
    log = vars_file.with_suffix(".log")
    socket = pathlib.Path(tempfile.gettempdir()) / f"fwsim-{os.getpid()}-{threading.get_ident()}.qmp"  # must be short
    log.unlink(missing_ok=True)
    cmd = ["timeout", str(seconds), "qemu-system-x86_64", "-name", "anathema-fwsim", "-machine", "q35,accel=kvm", "-cpu", "host", "-m", str(MEMORY_MB), "-smp", "1",
           "-display", "none", "-vga", "none", "-nic", "none", "-monitor", "none", "-serial", f"file:{log}",
           "-drive", f"if=pflash,format=raw,readonly=on,file={OVMF}/OVMF_CODE_4M.fd", "-drive", f"if=pflash,format=raw,file={vars_file}",
           "-kernel", str(WORK / "layer.efi"), "-append", f"{quirks} {plan}{' cold' if cold else ''}"]
    for i, image in enumerate(images):
        cmd += ["-drive", f"if=none,id=d{i},format=raw,snapshot=on,file={image}", "-device", f"ide-hd,drive=d{i},bus=ide.{i}"]
    halted = None
    if watch:
        cmd += ["-qmp", f"unix:{socket},server=on,wait=off"]
        with subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) as r:
            while r.poll() is None:
                time.sleep(0.2)
                halted = watch(log, socket)
                if halted:  # nothing more will come
                    r.terminate()
                    r.wait()
        socket.unlink(missing_ok=True)
    else:
        r = subprocess.run(cmd, capture_output=True, text=True)
    said = [l[3:] for l in log.read_text(errors="replace").splitlines() if l.startswith("@@ ")]
    if halted:
        said += [f"RUN {halted}", "END"]
    if not said or said[-1] != "END" or any(l.startswith("ERROR") for l in said):
        raise (Slow if r.returncode == 124 else RuntimeError)(f"{vars_file.stem}: exit {r.returncode}, {(r.stderr or '')[-300:]} last lines {said[-4:]}, log {log}")
    return said


class Start:
    def __init__(self, letter):
        self.letter, self.ran, self.restarts, self.menu = letter, None, 0, []


def starts(said):
    """The starts of the plan, and the entry list after each l."""
    runs, lists = [], []
    for l in said:
        word, _, rest = l.partition(" ")
        if word == "STEP":
            letter = rest.split()[1]
            if letter == "l":
                lists.append([])
            else:
                runs.append(Start(letter))
        elif word == "RUN":
            runs[-1].ran = rest
        elif word == "RESTART":
            runs[-1].restarts = int(rest)
        elif word == "MENU":
            runs[-1].menu.append(rest)
        elif word == "ENTRY":
            place, label, by, what, path = rest.split("|")
            lists[-1].append((place, label, by, what, path.endswith(" NEXT")))
    return runs, lists


Case = collections.namedtuple("Case", "design profile system layout")


def before(profile, system, layout, cold):
    """The PC as the user has it: the other system installed, started three times on this firmware."""
    v = WORK / "pcs" / f"{profile}.{system}.{layout}.fd"
    shutil.copy(OVMF / "OVMF_VARS_4M.fd", v)
    v.chmod(0o644)
    entry = SYSTEMS[system][1]
    if entry:
        edit(v, "system", entry[0], "\\" + entry[1].replace("/", "\\"), *place("other", layout))
    runs, _ = starts(start(v, drives(system, layout, None), PROFILES[profile][0], "aaa", cold))
    if [r.ran for r in runs] != ["other"] * 3:
        raise RuntimeError(f"{v.stem}: the other system alone doesn't start: {[r.ran for r in runs]}")
    if profile.startswith("stale-"):
        edit(v, "stale", profile.split("+")[0].removeprefix("stale-"), *place("other", layout))
    return v


def run(case, cold):
    base = WORK / "pcs" / f"{case.profile}.{case.system}.{case.layout}.fd"
    v = WORK / "pcs" / f"{'.'.join(case)}.fd"
    shutil.copy(base, v)
    if case.design in START:
        did = edit(v, case.design, *other_loader(case.system), *place("other", case.layout), *place("ours", case.layout))
        cold, watch = True, StartMenu(answer=case.profile in LONG)
    else:
        did, watch = edit(v, case.design, *place("ours", case.layout)), None
    plan = "a" * 24 + "l" if case.profile in LONG else None
    # 5 restarts, ours from the menu, 3 restarts; then the list, the other system from the menu, and the list again
    first = "aaraa" if "cmos" in case.profile else "aaaaa"
    runs, lists = starts(start(v, drives(case.system, case.layout, designed(case.design, case.system)), PROFILES[case.profile][0], plan or first + ("mmmaaalol" if case.profile == "f12-default" else "maaalol"), cold, watch, 900))
    for n in watch.answered if watch else []:
        runs[n].menu.append("asked")
    if KEEP:
        v.with_suffix(".log").rename(v.with_suffix(".kept"))
    else:
        v.with_suffix(".log").unlink()
    v.unlink()
    return did, runs, lists


class StartMenu:
    """Somebody at the PC: picks macOS by its number when the plan says so. Also notices a menu that waits for good."""

    def __init__(self, answer=False):
        self.pressed, self.size, self.since = None, 0, time.time()
        self.answer, self.answered = answer, []

    def __call__(self, log, socket):
        text = re.sub(r"\x1b\[[0-9;?=]*[A-Za-z]", "\n", log.read_text(errors="replace") if log.exists() else "")
        if len(text) != self.size:
            self.size, self.since = len(text), time.time()
        at = text.rfind("@@ STEP")
        this = text[at:]
        shown = re.findall(r"(\d)  macOS", this)
        if this.startswith("@@ STEP") and this.split()[3:4] == ["m"] and shown and self.pressed != at:
            self.pressed = at
            press(socket, shown[-1])
        if "Which system should start?" in this and "@@ RUN" not in this and time.time() - self.since > 15:
            if not self.answer:
                return "waits"
            self.since = time.time()
            self.answered.append(int(this.split()[2]))
            press(socket, "1")


def press(socket, key):
    with sockets.socket(sockets.AF_UNIX) as s:
        s.connect(str(socket))
        f = s.makefile("rw")
        f.readline()
        for c in [{"execute": "qmp_capabilities"}, {"execute": "send-key", "arguments": {"keys": [{"type": "qcode", "data": key}]}}]:
            f.write(json.dumps(c) + "\n"), f.flush(), f.readline()


# o the other system (?o after the menu waited and somebody picked it), A ours; o1 after one extra restart by our menu, d the other system started by our menu itself
def letter(r):
    if r.ran == "other":
        return ("?" if "asked" in r.menu else "") + ("d" if "direct" in r.menu else "o") + (str(r.restarts) if r.restarts else "")
    return {"ours": "A", "-": "-", "loop": "LOOP", "waits": "WAITS"}.get(r.ran, "nothing")


Verdict = collections.namedtuple("Verdict", "text taken reach stuck extra direct")


def verdict(case, did, runs, lists):
    """taken: ours started though nobody chose it. reach: it started when chosen in the boot menu. stuck: nothing or
    a loop. extra: the most restarts it took until a system ran. direct: our menu had to start the other system itself"""
    auto = [r for r in runs if r.letter in "ar"]  # with f12-default, being the default after three picks counts too
    wrong = "ours"
    if case.design == "start-macos":  # here ours is wanted, and the other system unasked is the mistake
        wrong = "other"
    if case.design in ONCE:  # ours is meant to start at the first restart
        auto = auto[1:]
    text = " ".join("[" + letter(r) + "]" if r.letter in "mo" else letter(r) for r in runs)
    return Verdict(text, any(r.ran == wrong for r in auto), next((r.ran == "ours" for r in runs if r.letter == "m"), False),
                   any(r.ran in ("loop", "waits", "nothing") for r in runs), max(r.restarts for r in runs), any("direct" in r.menu for r in runs))


ONCE = {"beta1"}
KEEP = "--keep-logs" in sys.argv


def setup(build):
    """The programs and empty work folders; one run at a time."""
    WORK.mkdir(exist_ok=True)
    lock = open(WORK / "lock", "w")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        sys.exit("another run is going on in this folder")
    if build:
        sh("cargo", "build", "-j2", "--release", "--target", "x86_64-unknown-uefi", cwd=HERE / "efi")
        arrange = "pub fn arrange" in (HERE.parent / "gui/installer/src/efi.rs").read_text()
        sh("cargo", "build", "-j2", *(["--features", "arrange"] if arrange else []), cwd=HERE / "install")
        for f in ["layer.efi", "standin.efi"]:
            shutil.copy(HERE / "efi/target/x86_64-unknown-uefi/release" / f, WORK / f)
        shutil.copy(HERE / "install/target/debug/fwsim-install", WORK)
    for d in ["drives", "pcs"]:
        shutil.rmtree(WORK / d, ignore_errors=True)
        (WORK / d).mkdir()
    return lock


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("-d", "--designs", default=",".join(d for d in DESIGNS if d not in START), help="also " + ", ".join(START))
    a.add_argument("-q", "--profiles", default=",".join(PROFILES))
    a.add_argument("-p", "--pcs", default=",".join(f"{s}/{l}" for s in SYSTEMS for l in LAYOUTS), help="system/layout")
    a.add_argument("--cold", action="store_true")
    a.add_argument("--keep-logs", action="store_true", help="work/pcs/*.kept: everything on the serial port")
    a.add_argument("--no-build", action="store_true")
    o = a.parse_args()
    lock = setup(not o.no_build)
    designs, profiles = o.designs.split(","), list({"guard": GUARD, "long": LONG}[o.profiles]) if o.profiles in ("guard", "long") else o.profiles.split(",")
    PROFILES.update(GUARD | LONG)
    pcs = [p.split("/") for p in o.pcs.split(",")]
    for (system, layout), d in itertools.product(pcs, [None] + designs):
        drives(system, layout, d and designed(d, system))
    began, failed, results = time.time(), [], {}
    with concurrent.futures.ThreadPoolExecutor(VMS) as pool:
        def each(work):
            for f in concurrent.futures.as_completed(work):
                try:
                    yield work[f], f.result()
                except Exception as e:
                    failed.append(f"{work[f]}: {e}")
        ready = [k for k, _ in each({pool.submit(before, q, s, l, o.cold): (q, s, l) for q in profiles for s, l in pcs})]
        cases = [Case(d, *k) for k in ready for d in designs]
        for case, r in each({pool.submit(run, c, o.cold): c for c in cases}):
            results[case] = r
    report(results, designs, profiles, pcs)
    print(f"\n{len(results)} combinations in {time.time() - began:.0f} s, {len(failed)} failed")
    print("\n".join(failed[:20]))
    sys.exit(bool(failed))


def report(results, designs, profiles, pcs):
    with open(WORK / "results.tsv", "w") as f:
        print("design\tprofile\tsystem\tdrives\tstarts\ttaken over\treachable\tstuck\textra restarts\tinstaller said\tlist at the end", file=f)
        for c in sorted(results):
            did, runs, lists = results[c]
            v = verdict(c, *results[c])
            entries = ", ".join(f"{p}:{label}({what}{', next' if n else ''})" for p, label, by, what, n in (lists or [[]])[-1])
            print(*c, v.text, *("yes" if x else "no" for x in v[1:4]), v.extra, did, entries, sep="\t", file=f)
    print("On how many PCs: ours starts unasked / can't be reached from the boot menu. +n: restarts our menu adds,")
    print("d: on some, our menu has to start the other system itself")
    print("| firmware | " + " | ".join(designs) + " |\n|" + "---|" * (len(designs) + 1))
    for q in profiles:
        row = []
        for d in designs:
            v = [verdict(c, *r) for c, r in results.items() if (c.design, c.profile) == (d, q)]
            taken, lost, stuck = sum(x.taken for x in v), sum(not x.reach for x in v), sum(x.stuck for x in v)
            cell = "ok" if not taken and not lost else f"{taken} / {lost}"
            extra = max((x.extra for x in v), default=0)
            row.append(cell + (f" +{extra}" if extra else "") + (" d" if any(x.direct for x in v) else "") + (f", {stuck} STUCK" if stuck else ""))
        print(f"| {q} | " + " | ".join(row) + " |")
    print("\nThe reported cases with beta1's design (starts: 5 restarts, [from the menu], 3 restarts, [the other from the menu]):")
    for c in sorted(results):
        v = verdict(c, *results[c])
        if c.design != "beta1" or not v.taken:
            continue
        listed = [(label, n) for p, label, _, _, n in (results[c][2] or [[]])[-1]]
        if c.system == "windows" and [x[0] for x in listed] == ["Windows Boot Manager", "Anathema"]:
            print(f"  npcplayz: {c.profile}, {c.layout}: {v.text}" + (" (but BootNext is still set, bcdedit would show a bootsequence)" if any(n for _, n in listed) else ""))
        if c.system == "opencore":
            print(f"  alexcv:   {c.profile}, {c.layout}: {v.text}")


if __name__ == "__main__":
    main()
