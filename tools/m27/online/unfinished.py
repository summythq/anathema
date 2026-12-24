"""The record of a started installation, so that one which was cut off can be started again.

Before the first byte goes to the partition, the temporary folder "ana-..." on the ESP gets a small file that names the
partition, the image and the boot files. It goes away with the folder when the installation is complete. A retry needs
three things to agree: the record, the partition's GPT identity, and the partition's first block, which is the image's.
"""
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import shutil

from installer import require
from previous import BUNDLES, DUMP, FIRMWARE, LOGS, companion_file, previous_file
from staged import BLOCK, LOADER, MENU, VISIBILITY, SETTINGS, SUPPORT, regular, sha256

NAME = "started.json"
FOLDER = re.compile(r"ana-[0-9a-z_-]{8,36}")
DIRS = ("anathema", "EFI/Anathema")
OURS = {f"anathema/{name}" for name in SUPPORT} | {"anathema/xcpu.txt", LOADER, MENU, VISIBILITY, SETTINGS, "anathema/boot-order-before.txt"}


@dataclass(frozen=True)
class Record:
    disk_uuid: str
    guid: str
    start: int
    size: int
    sha256: str          # the image
    block0: str          # its first block
    volume_uuid: str
    boot: tuple          # (name, sha256) of the new boot files
    prior: str | None    # the replaced system's volume UUID
    prior_boot: tuple    # its boot files on this ESP

    settings: str | None = None
    original_order: str | None = None

    def target(self):
        return self.disk_uuid, self.guid, self.start, self.size


def first_block(src):
    src.seek(0)
    return hashlib.sha256(src.read(BLOCK)).hexdigest()


def make(selected, src, receipt):
    prior = selected.prior
    return Record(selected.disk_uuid, selected.guid, selected.start, selected.size, receipt["sha256"], first_block(src),
                  receipt["volume_uuid"], tuple(sorted(receipt["boot"].items())),
                  prior.installation.volume if prior else None,
                  prior.files if prior and prior.external is None else (),
                  selected.menu.settings if selected.menu else None, selected.original_order)


def write(tmp, record):
    with (tmp / NAME).open("x") as dest:
        json.dump({"version": 1, **record.__dict__}, dest, indent=1)
        dest.flush()
        os.fsync(dest.fileno())
    fd = os.open(tmp, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def read(folder):
    """The folder's record. None: it has none, or one that was cut off itself, so nothing was written yet."""
    path = folder / NAME
    if not path.exists() or not path.stat().st_size:
        return None
    require(regular(path).stat().st_size <= 1 << 20, f"Unexpected file in {folder.name}")
    try:
        data = json.loads(path.read_text())
        require(data.pop("version") == 1, "version")
        for key in ("boot", "prior_boot"):
            data[key] = tuple((str(name), str(digest)) for name, digest in data[key])
        return Record(**data)
    except (ValueError, TypeError, KeyError, AttributeError, RuntimeError):
        raise RuntimeError(f"Unreadable {NAME} in {folder.name} on the ESP") from None


def folders(esp):
    return sorted(p for p in esp.iterdir() if FOLDER.fullmatch(p.name.lower()) and p.is_dir() and not p.is_symlink())


def find(esp, target):
    """The record of an installation to exactly this partition that was cut off, or None."""
    found = {record for record in map(read, folders(esp)) if record and record.target() == target}
    require(len(found) < 2, "Several different unfinished installations to this partition on the ESP")
    return found.pop() if found else None


def tree(folder, prefix):
    out = {}
    for path in folder.rglob("*"):
        require(not path.is_symlink(), "Redirected boot files on the ESP")
        relative = path.relative_to(folder).as_posix()
        if path.is_dir():
            require(prefix == "anathema" and relative.lower() in BUNDLES | {FIRMWARE}, "Unknown boot directory on the ESP")
        else:
            if "/" in relative:
                group = relative.lower().split("/")[0]
                if group == FIRMWARE:
                    require(DUMP.fullmatch(path.name.lower()), "Unexpected file in previous firmware directory")
                else:
                    require(group in BUNDLES and companion_file(group, path.name.lower()), "Unexpected Companion file")
            out[prefix + "/" + relative] = sha256(previous_file(path))
    return out


def fold(files, folder):
    # Without xboot's own logs: someone may have tried to start the old system after the cut.
    out = {}
    for name, digest in files:
        name = name.casefold()
        if name.startswith(folder.casefold() + "/") and name.removeprefix("anathema/") not in LOGS \
                and not name.startswith(f"anathema/{FIRMWARE}/"):
            out[name] = digest
    return out


def boot_state(esp, record):
    """What stands in each of the two boot directories after the cut: "free", "new" or "old". Anything else is refused."""
    state = {}
    for name in DIRS:
        folder = esp / name
        if not folder.exists() and not folder.is_symlink():
            state[name] = "free"
            continue
        require(folder.is_dir() and not folder.is_symlink(), f"Redirected /{name} on the ESP")
        files = fold(tree(folder, name).items(), name)
        if files == fold(record.boot, name):
            state[name] = "new"
        elif files and files == fold(record.prior_boot, name):
            state[name] = "old"
        else:
            raise RuntimeError(f"/{name} on the ESP is neither the old system's nor the new one's. Refusing to replace it.")
    return tuple(state.items())


def removable(folder):
    """Only what an installer of ours puts there, so that no other file can go with it."""
    for path in folder.rglob("*"):
        name = path.relative_to(folder).as_posix()
        if path.is_symlink() or (path.is_dir() and name not in (*DIRS, "EFI", "probe", "renamed")) \
                or (not path.is_dir() and name not in OURS | {NAME}):
            return False
    return True


def copies(esp, target):
    """The boot files in the folders of unfinished installations to `target`. A retry copies them again."""
    return [folder / name for folder in folders(esp) if (record := read(folder)) and record.target() == target
            and removable(folder) for name in DIRS if (folder / name).is_dir()]


def reclaimable(esp, target):
    return sum(path.stat().st_size for folder in copies(esp, target) for path in folder.rglob("*") if path.is_file())


def slim(esp, target):
    """Make room for the new copy. The records stay until the installation is complete."""
    for folder in copies(esp, target):
        shutil.rmtree(folder)


def clean(esp, target, void):
    """Remove folders of installations that were cut off: those that never wrote and, when their record is `void`
    (the partition is complete, or proven to hold something else), those to `target`."""
    for folder in folders(esp):
        try:
            record = read(folder)
        except RuntimeError as error:
            print(f"{error}. Left alone.")
            continue
        if record and record.target() == target and not void:
            continue
        if (record is None or record.target() == target) and removable(folder):
            print(f"Removing /{folder.name} of an unfinished installation from the ESP.")
            shutil.rmtree(folder)
        else:
            print(f"Left alone: /{folder.name} on the ESP.")
