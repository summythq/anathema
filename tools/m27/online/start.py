"""Shared-ESP adaptation of gui/installer/src/{efi,bootmove}.rs."""
from contextlib import contextmanager
from dataclasses import dataclass
import hashlib
import os
from pathlib import Path
import re
import struct
import subprocess
from uuid import UUID

from installer import require
import staged

GLOBAL = "-8be4df61-93ca-11d2-aa0d-00e098032b8c"
VARS = Path("/sys/firmware/efi/efivars")
PLANNER = Path(__file__).resolve().with_name("boot-plan.exe" if os.name == "nt" else "boot-plan")
SAVED = "anathema/boot-order-before.txt"
OWN = r"\EFI\Anathema\menu.efi"
FALLBACK = r"\EFI\BOOT\BOOTX64.EFI"
CFG = re.compile(r"default=(other|macos)\nname=([ -~]{1,80})\npart=([a-f0-9]{32})\npath=(\\[ -~]+)\n")


def parse_settings(data):
    match = CFG.fullmatch(data.decode("ascii"))
    require(len(data) <= 2048 and match, "Invalid previous start.cfg")
    return match.groups()


def read(name):
    try:
        return (VARS / (name + GLOBAL)).read_bytes()
    except FileNotFoundError:
        return None


def write(name, value):
    path = VARS / (name + GLOBAL)
    if value is None:
        path.unlink()
        return
    # efivarfs needs the attributes and value in one write, without O_TRUNC.
    # Boot entries are create-only. A racing new variable must never be overwritten.
    fd = os.open(path, os.O_WRONLY | (0 if name == "BootOrder" else os.O_CREAT | os.O_EXCL), 0o600)
    try:
        require(os.write(fd, value) == len(value), "Short firmware write")
    finally:
        os.close(fd)


@dataclass(frozen=True)
class Menu:
    settings: str
    other_hash: str
    number: int
    before: dict
    after: dict

    def describe(self):
        first, label, _, path = parse_settings(self.settings.encode())
        print(f"Start first: {'macOS' if first == 'macos' else label}. Other loader: {path}")
        action = "Reuse" if self.before[f"Boot{self.number:04X}"] else "Create"
        print(f"{action} Boot{self.number:04X} Anathema: {OWN}. Shared fallback unchanged.")
        for title, values in (("Current", self.before), ("Planned", self.after)):
            order = struct.iter_unpack("<H", values["BootOrder"][4:])
            print(f"{title} BootOrder: " + " ".join(f"{n:04X}" for n, in order))
        print("No installer BootNext change.")


def choice(answer, earlier=None):
    value = answer.strip().lower() or earlier or "other"
    require(value in ("other", "macos"), "Choose other or macos")
    return value


def plan(esp, ident, extent, first=None, saved=None):
    # Unlike a dedicated ESP, this can already have a foreign fallback. Never
    # claim it. A second xboot would take precedence over our verified loader.
    fallback = esp / FALLBACK[1:].replace("\\", "/")
    if fallback.exists():
        require(not staged.is_loader(staged.regular(fallback).read_bytes()),
                "Another xboot at the fallback path would override this installation")
    guid = UUID(ident).bytes_le
    earlier = parse_settings(saved.encode()) if saved else None
    if earlier:
        require(earlier[2] == guid.hex(), "Previous menu names another ESP")
    order = read("BootOrder")
    require(order and len(order) >= 6 and len(order) % 2 == 0, "Cannot read UEFI BootOrder")
    ids = [i for i, in struct.iter_unpack("<H", order[4:])]
    require(len(set(ids)) == len(ids), "Duplicate UEFI boot numbers")
    once = read("BootNext")
    require(once is None or len(once) == 6, "Invalid BootNext")
    before = {"BootOrder": order, "BootNext": once}
    used = set(ids)
    if once:
        used.add(int.from_bytes(once[4:], "little"))
    for path in VARS.iterdir():
        match = re.fullmatch(r"Boot([0-9a-fA-F]{1,4})-.+", path.name, re.I)
        if match:
            used.add(int(match[1], 16))
    for n in sorted(used):
        key = f"Boot{n:04X}"
        before[key] = read(key)
    free = next((i for i in range(65536) if i not in used), -1)
    snapshot = "".join(f"{key} {value.hex()}\n" for key, value in before.items() if value)
    require(PLANNER.is_file(), "Build boot-plan first (docs/partition-install.md)")

    def preview(value):
        proc = subprocess.run([PLANNER, guid.hex(), value, str(free), earlier[3] if earlier else "-", extent],
                              input=snapshot, text=True, capture_output=True)
        require(proc.returncode == 0, proc.stderr.strip() or "Cannot plan the start menu")
        return proc.stdout.split("\n", 6)

    default = earlier[0] if earlier else "other"
    if first is None:
        print("\n".join(preview(default)[3:6]))
        first = input(f"Choose 1 or 2 [{1 if default == 'other' else 2}] > ")
    key, entry, new_order, _, _, _, settings = preview(choice({"1": "other", "2": "macos"}.get(first, first), default))
    _, _, _, path = parse_settings(settings.encode())
    loader = esp.joinpath(*path[1:].split("\\"))
    require(loader.is_file() and not loader.is_symlink() and loader.resolve().is_relative_to(esp.resolve()),
            "Missing or redirected other loader")
    data = loader.read_bytes()
    require(data.startswith(b"MZ") and not staged.is_loader(data) and b"anathema-start-menu" not in data,
            "The other boot entry does not point to an independent EFI program")
    before.setdefault(key, None)
    after = {**before, key: bytes.fromhex(entry), "BootOrder": bytes.fromhex(new_order)}
    return Menu(settings, hashlib.sha256(data).hexdigest(), int(key[4:], 16), before, after)


def verify(values):
    require(all(read(k) == v for k, v in values.items()), "UEFI entries or boot order changed")


@contextmanager
def arranged(menu):
    verify(menu.before)
    changed = []
    try:
        for key in (f"Boot{menu.number:04X}", "BootOrder"):
            if menu.before[key] != menu.after[key]:
                require(read(key) == menu.before[key], f"{key} changed")
                write(key, menu.after[key])
                changed.append(key)
                require(read(key) == menu.after[key], f"Firmware refused {key}")
        verify(menu.after)
        yield
    except BaseException:
        for key in reversed(changed):
            if key == "BootOrder" or read(key) == menu.after[key]:
                write(key, menu.before[key])
        verify(menu.before)
        raise
