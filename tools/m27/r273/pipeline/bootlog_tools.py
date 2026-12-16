"""Check the 27.3 utilities used by the diagnostic daemon, before and after AOT."""
import argparse
from pathlib import Path
import plistlib
import struct
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
import machox
from builds import M27_BUILD


TOOLS = ("usr/sbin/diskutil", "usr/bin/plutil", "sbin/dmesg", "usr/bin/uptime",
         "bin/ps", "bin/launchctl", "usr/bin/log")


def executable(data, cpu):
    if not data or len(data) < 32:
        return False
    magic, arch, _, kind = struct.unpack_from("<4I", data)
    return (magic, arch, kind) == (machox.MH_MAGIC_64, cpu, machox.MH_EXECUTE)


def check(root, aot=None):
    version = root / "System/Library/CoreServices/SystemVersion.plist"
    if plistlib.loads(version.read_bytes()).get("ProductBuildVersion") != M27_BUILD:
        raise ValueError(f"expected macOS 27.3 build {M27_BUILD}")
    builds = {}
    if aot:
        for line in (aot / "list.tsv").read_text().splitlines():
            key, name = line.split("\t", 1)
            if key in TOOLS:
                builds[key] = aot / name
    extras = []
    for rel in TOOLS:
        src = builds.get(rel, root / rel)
        data = src.read_bytes()
        if executable(machox.x86_slice(data), machox.CPU_X86_64):
            continue
        if not aot and any(cpu == machox.CPU_ARM64 and executable(data[off:off+size], cpu)
                           for cpu, _, off, size in machox.slices(data)):
            extras.append(rel)
            continue
        raise ValueError(f"{rel} has no usable x86_64 executable. Rebuild step 40 with M27_BOOTLOG=1.")
    return extras


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--aot", type=Path, help="verify staged output instead of listing extra targets")
    args = parser.parse_args()
    try:
        for target in check(args.root, args.aot):
            print(target)
    except (ValueError, OSError, struct.error, plistlib.InvalidFileException) as exc:
        sys.exit(f"bootlog preflight: {exc}")
