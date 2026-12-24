#!/usr/bin/env python3
"""A real OpenCore (its public release, no Apple files) as the other system, on its own drive, by-the-book firmware.

Its drive has a second partition with a stand-in for the user's macOS at \\System\\Library\\CoreServices\\boot.efi, which
is what OpenCore is meant to start. Starts: the installation's restart, two more, ours from OpenCore's own picker
(the key is pressed in the VM), two more. Same requirements as run.py, plus the download.
"""
import concurrent.futures, hashlib, itertools, plistlib, re, shutil, sys, time, urllib.request, zipfile, io
import run

URL = "https://github.com/acidanthera/OpenCorePkg/releases/download/1.0.8/OpenCore-1.0.8-RELEASE.zip"
SHA256 = "2011e8b7216ecb2645d97ea710df965947edd406846e92050b9bc4190be6d27b"

HIDE = ("EFI/BOOT/.contentVisibility", b"Disabled")
DESIGNS = {
    "beta1": ("beta1", [run.FALLBACK]),
    "beta1-hidden": ("beta1", [run.FALLBACK, HIDE]),  # the file that tells OpenCore not to list the fallback file
    "named-last": ("named-last", [run.OWN]),
    "unlisted": ("unlisted", [run.OWN]),
    "menu": ("menu", [run.FALLBACK, "menu"]),
    "menu-ok": ("menu", [run.FALLBACK, "menu-ok"]),  # goes back to the OpenCore that started it, with success
    "menu-nf": ("menu", [run.FALLBACK, "menu-nf"]),  # the same with EFI_NOT_FOUND
    "menu-hidden": ("menu", [run.FALLBACK, "menu", HIDE]),
} | {d: (d, None) for d in run.START}  # the real start menu
# how the firmware gets to OpenCore, RequestBootVarRouting, which drive is on the first port
STARTED = {"fallback": None, "own-entry": ("OpenCore", "\\EFI\\OC\\OpenCore.efi")}
# "no-picker": routing off and ShowPicker off
ROUTING = {"routing": True, "no-routing": False, "no-picker": False}
LAYOUTS = ["two", "two-ours-first"]


def release():
    path = run.HERE / "work" / URL.rsplit("/", 1)[1]
    if not path.exists():
        path.write_bytes(urllib.request.urlopen(URL).read())
    if hashlib.sha256(path.read_bytes()).hexdigest() != SHA256:
        sys.exit(f"{path} is not the expected release")
    return zipfile.ZipFile(io.BytesIO(path.read_bytes()))


def files(z, routing, picker):
    """The least that shows the picker and starts a file: the release's sample settings without anything for macOS."""
    c = plistlib.loads(z.read("Docs/Sample.plist"))
    for k in ("Add", "Delete", "Patch"):
        c["ACPI"][k] = []
    for k in ("Add", "Block", "Force", "Patch"):
        c["Kernel"][k] = []
    c["Booter"]["MmioWhitelist"] = c["Booter"]["Patch"] = []
    c["DeviceProperties"] = {"Add": {}, "Delete": {}}
    c["NVRAM"].update(Add={}, Delete={}, LegacySchema={}, WriteFlash=False)
    c["PlatformInfo"].update(Automatic=False, UpdateDataHub=False, UpdateNVRAM=False, UpdateSMBIOS=False)
    c["Misc"].update(Entries=[], Tools=[])
    c["Misc"]["Boot"].update(ShowPicker=picker, Timeout=2, LauncherOption="Disabled", PickerMode="Builtin")
    c["Misc"]["Security"].update(ScanPolicy=0, SecureBootModel="Disabled", Vault="Optional", DmgLoading="Any", AllowSetDefault=True)
    c["UEFI"]["APFS"].update(EnableJumpstart=False)
    c["UEFI"]["Drivers"] = [d for d in c["UEFI"]["Drivers"] if d["Path"] == "OpenRuntime.efi"]
    c["UEFI"]["Output"].update(TextRenderer="SystemText", ProvideConsoleGop=False)
    c["UEFI"]["Quirks"].update(RequestBootVarRouting=routing)
    # the two .contentVisibility files of the release keep OpenCore from listing, and starting, itself
    return [(run.FALLBACK, z.read("X64/EFI/BOOT/BOOTx64.efi")), HIDE, ("EFI/OC/.contentVisibility", HIDE[1]),
            ("EFI/OC/OpenCore.efi", z.read("X64/EFI/OC/OpenCore.efi")),
            ("EFI/OC/Drivers/OpenRuntime.efi", z.read("X64/EFI/OC/Drivers/OpenRuntime.efi")),
            ("EFI/OC/config.plist", plistlib.dumps(c))]


class Picker(run.StartMenu):
    """Reads OpenCore's picker from the serial log and presses the key of our entry at the step where the plan says p.
    What has happened when nothing more will come: OpenCore stopped, waits in its picker, or starts us
    over and over."""

    def __init__(self):
        super().__init__()
        self.lists, self.pressed, self.size, self.since = [], None, 0, time.time()
        self.stopped = None

    def __call__(self, log, socket):
        text = re.sub(r"\x1b\[[0-9;?=]*[A-Za-z]", "\n", log.read_text(errors="replace") if log.exists() else "")
        if "Halting on critical error" in text:
            return "halts"
        this = text[max(text.rfind("@@ STEP"), 0):]
        if this.count("@@ MENU return") > 5:
            return "loop"
        if len(text) != self.size:
            self.size, self.since = len(text), time.time()
        elif "@@ MENU return" in this and time.time() - self.since > 20:
            return "picker"
        # our own start menu, where the firmware started it
        if "Which system should start?" in this and "@@ RUN" not in this and time.time() - self.since > 15:
            return "waits"
        steps = list(re.finditer(r"@@ STEP \d+ (\w)", text))
        if not steps or steps[-1][1] != "p" or self.pressed == steps[-1].start():
            return
        shown = re.findall(r"(?m)^\W*(\d)\.\s+(.*?)\s*$", text[steps[-1].start():])
        if not shown:
            return
        self.pressed = steps[-1].start()
        self.lists = shown
        ours = [n for n, name in shown if "OURS" in name.upper()]
        if ours:
            run.press(socket, ours[0])


def loader(started):
    return STARTED[started] or ("OpenCore", "\\EFI\\BOOT\\BOOTX64.EFI")


def one(case):
    started, routing, layout, design = case
    v = run.WORK / "pcs" / f"oc.{'.'.join(case)}.fd"
    shutil.copy(run.OVMF / "OVMF_VARS_4M.fd", v)
    v.chmod(0o644)
    if STARTED[started]:
        run.edit(v, "system", *STARTED[started], *run.place("other", layout))
    theirs, empty, ours = (run.WORK / "drives" / f"{n}.img" for n in (f"oc-{routing}", "ours-none", f"oc-{design}" + (f"-{started}" if design in run.START else "")))
    ports = lambda other: [other, theirs] if layout == "two-ours-first" else [theirs, other]
    runs, _ = run.starts(run.start(v, ports(empty), "book", "aa", True, Picker(), 200))
    if [r.ran for r in runs] != ["tahoe"] * 2:
        raise RuntimeError(f"OpenCore alone doesn't start its macOS: {[r.ran for r in runs]}")
    theirs_first = [*loader(started), *run.place("other", layout)] if design in run.START else []
    did = run.edit(v, DESIGNS[design][0], *theirs_first, *run.place("ours", layout))
    picker = Picker()
    runs, lists = run.starts(run.start(v, ports(ours), "book", "aaapaal", True, picker, 400))
    return did, runs, picker.lists


def text(r):
    n = f"{r.restarts}" if r.restarts else ""
    return {"tahoe": "o", "ours": "A", "loop": "LOOP", "waits": "WAITS", "halts": "HALTS", "picker": "PICKER"}.get(r.ran, "?") + n + ("d" if "direct" in r.menu else "")


def main():
    lock = run.setup("--no-build" not in sys.argv)
    z = release()
    for name, on in ROUTING.items():
        run.drive(f"oc-{name}", [("other", files(z, on, name != "no-picker")), ("tahoe", ["System/Library/CoreServices/boot.efi"])])
    run.drive("ours-none", [])
    for name, (_, f) in DESIGNS.items():
        if f:
            run.drive(f"oc-{name}", [("ours", f)])
        elif (run.WORK / "anathema-start-menu.efi").exists():
            for started in STARTED:
                run.drive(f"oc-{name}-{started}", [("ours", run.designed(name, loader(started)))])
    wanted = [a for a in sys.argv[1:] if not a.startswith("-")]
    cases = [c for c in itertools.product(STARTED, ROUTING, LAYOUTS, DESIGNS) if not wanted or c[3] in wanted or ".".join(c) in wanted]
    began, failed = time.time(), 0
    print("| OpenCore started by | routing | first port | design | 3 starts, [picked in the picker], 2 starts | the picker shows |\n|---|---|---|---|---|---|")
    with concurrent.futures.ThreadPoolExecutor(run.VMS) as pool:
        for case, f in [(c, pool.submit(one, c)) for c in cases]:
            row = [case[0], case[1], "ours" if case[2] == "two-ours-first" else "OpenCore", case[3]]
            try:
                did, runs, shown = f.result()
                row += [" ".join(f"[{text(r)}]" if r.letter == "p" else text(r) for r in runs), ", ".join(f"{n} {name}" for n, name in shown)]
            except Exception as e:
                failed += 1
                row += [f"FAILED: {e}", ""]
            print("| " + " | ".join(row) + " |", flush=True)
    print(f"\n{len(cases)} cases in {time.time() - began:.0f} s, {failed} failed")
    sys.exit(bool(failed))


if __name__ == "__main__":
    main()
