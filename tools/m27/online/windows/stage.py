"""Build in Linux storage. Never open a Windows disk, partition or ESP here."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import installer as online
from installer import GIB, MIB, require


def prepare_header(tmp, header):
    # PR 134's m27aot points to the CI checkout. Supply only the header matching
    # the verified 8b13168 runtime, including on Windows checkouts with CRLF.
    data = header.read_bytes().replace(b"\r\n", b"\n")
    require(hashlib.sha256(data).hexdigest() == "c24e845d1bc002a5da29804ef11f6baec59eb444d74f60c5eaee3eb446c3e020",
            "Expected tools/m27/aot/rt/aot.h from 8b13168")
    include = tmp / "include"
    include.mkdir()
    (include / "aot.h").write_bytes(data)
    return include


def extract(image, digest, tmp):
    require(image.is_file() and image.stat().st_size == 1536 * MIB, "Expected the online USB image file")
    with image.open("rb") as f:
        require(hashlib.file_digest(f, "sha256").hexdigest() == digest.lower(), "Wrong installer image hash")
    squash = tmp / "live.squashfs"
    # Same offset and paths as package.sh. No loop device or root privileges needed.
    online.run("mcopy", "-i", f"{image}@@{MIB}", "::/live/filesystem.squashfs", squash)
    online.run("unsquashfs", "-no-progress", "-d", tmp / "root", squash, "opt/anathema")
    bundle = tmp / "root/opt/anathema"
    online.CORE = bundle / "anathema-core"
    online.ASSETS = bundle / "assets"
    online.check_assets(live=False)
    require(b"license-sha256" in online.CORE.read_bytes(), "Need a license-bound engine")
    # Exercise the portable compiler's header search before the long extraction.
    os.environ["CPATH"] = str(prepare_header(tmp, Path(__file__).resolve().parents[2] / "aot/rt/aot.h"))
    builtin = Path(online.output("clang-19", "-print-resource-dir")) / "include"
    online.run("clang-19", "-target", "x86_64-apple-macos14.0", "-nostdinc", "-isystem", builtin,
               "-c", "-x", "c", "-", "-o", tmp / "probe.o", input=b'#include "aot.h"\ncpu_t probe;\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    parser.add_argument("sha256")
    parser.add_argument("--size-mib", type=int, help="exact size of the intended partition, omit for preview")
    parser.add_argument("--jobs", type=int, default=2, help="compiler job budget (1-64, default 2)")
    args = parser.parse_args()
    if not 1 <= args.jobs <= 64:
        parser.error("--jobs must be between 1 and 64")
    require(os.geteuid() != 0, "Run as the normal WSL user")
    os.umask(0o077)
    work = Path.home() / ".local/share/anathema/windows"
    work.mkdir(parents=True, exist_ok=True)
    require(online.output("stat", "-f", "-c", "%T", work) == "ext2/ext3",
            "WSL needs an ext4 workspace for Unix permissions and links")
    with tempfile.TemporaryDirectory(dir=work) as name:
        tmp = Path(name)
        extract(args.image.resolve(), args.sha256, tmp)
        terms = online.engine("fetch", "--cache", tmp / "preview", preview=True)
        if args.size_mib is None:
            print("27.3 catalog and license available. No acceptance, download or target write.")
            return
        size = args.size_mib * MIB
        require(size >= 32 * GIB, "Select a partition of at least 32 GiB")
        out = work / "out"
        receipt = out / "apfs.sha256"
        receipt.unlink(missing_ok=True)
        os.environ["TMPDIR"] = str(tmp)
        print(f"WSL workspace free: {shutil.disk_usage(work).free // GIB} GiB. "
              "Check the actual Windows host free space too.")
        password = online.review(terms)
        print(f"Compiler job budget: {args.jobs}. Progress counts binaries, which vary in size.")
        online.build(work / "cache", out, size, terms, password, jobs=args.jobs)
        apfs = out / "apfs.img"
        require(apfs.stat().st_size == size, "The built APFS image does not fit the selected partition")
        with apfs.open("rb") as f:
            receipt.write_text(hashlib.file_digest(f, "sha256").hexdigest() + "\n")
        print("Staged. No Windows partition has been modified.")
        print(online.output("wslpath", "-w", out))


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
