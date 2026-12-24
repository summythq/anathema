"""Stage macOS 27.3 on Linux or WSL2. No target disk or EFI access."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile

import installer as online
import staged
from installer import GIB, MIB, require


def check_engine():
    online.check_assets(live=False)
    # Older bundles accept unknown options. Refuse them before fetching any payload.
    core = online.CORE.read_bytes()
    require(all(marker in core for marker in (b"license-sha256", b"--installed", b"--aot-glue", b"26C62")),
            "Expected a 26C62 engine with license binding and installed-system support")
    # engine-bundle.sh can refresh xboot without rebuilding the companion app.
    # Check both binaries in the hash-verified bundle, not just the core version.
    helper = online.ASSETS / "Anathema.app/Contents/MacOS/anathema-update-helper"
    require(b"too old for a shared boot partition" in staged.regular(helper).read_bytes(),
            "Unsafe updater for a shared EFI partition. Use a bundle with a rebuilt companion helper (#442).")
    require(staged.TWO_PLACES in staged.regular(online.ASSETS / "BOOTX64.EFI").read_bytes(),
            "This bundle needs a loader that supports a shared EFI partition (#442).")
    require("cranelift" in online.output(online.ASSETS / "m27aot", "--backends").splitlines(),
            "The bundle needs m27aot with Cranelift")


def extract(image, digest, tmp):
    require(image.is_file(), "Expected the Linux core tarball or the raw text installer image")
    # The input can live on a shared Windows drive. Extract only the private copy we hashed.
    source = tmp / "source"
    checksum = hashlib.sha256()
    with image.open("rb") as src, source.open("xb") as dst:
        while data := src.read(4 * MIB):
            checksum.update(data)
            dst.write(data)
    require(checksum.hexdigest() == digest.lower(), "Wrong installer image hash")
    if source.stat().st_size == 1536 * MIB:
        squash = tmp / "live.squashfs"
        # Same offset and paths as package.sh. No loop device or root privileges needed.
        online.run("mcopy", "-i", f"{source}@@{MIB}", "::/live/filesystem.squashfs", squash)
        online.run("unsquashfs", "-no-progress", "-d", tmp / "root", squash, "opt/anathema")
        bundle = tmp / "root/opt/anathema"
    else:
        with tarfile.open(source, "r:gz") as archive:
            archive.extractall(tmp / "root", filter="data")
        roots = list((tmp / "root").glob("*/anathema-core"))
        require(len(roots) == 1, "Expected one anathema-core in the Linux bundle")
        bundle = roots[0].parent
    online.CORE = bundle / "anathema-core"
    online.ASSETS = bundle / "assets"
    check_engine()


def prepare_output(out):
    # Core's completion stamps cover inputs, not the bytes still on disk. A retry
    # must not issue a new receipt for a damaged image or a missing xcpu.txt.
    stamps = out / ".done"
    require(not out.is_symlink() and not stamps.is_symlink(), "Redirected build output")
    (out / staged.RECEIPT).unlink(missing_ok=True)
    for step in ("apfs", "kernel", "esp"):
        (stamps / step).unlink(missing_ok=True)


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path, help="Linux core .tar.gz or raw online installer .img")
    parser.add_argument("sha256", help="expected SHA-256 from the trusted publisher")
    parser.add_argument("--work-dir", type=Path, default=Path.home() / ".local/share/anathema/partition")
    parser.add_argument("--windows-path", action="store_true", help="print the WSL output path for Windows")
    sizes = parser.add_mutually_exclusive_group()
    sizes.add_argument("--size-bytes", type=int, help="exact partition size from the plan, omit for preview")
    sizes.add_argument("--size-mib", type=int, help="for partitions sized in whole MiB only")
    parser.add_argument("--jobs", type=int, default=2, help="compiler job budget (1-64, default 2)")
    args = parser.parse_args()
    if not re.fullmatch("[0-9a-fA-F]{64}", args.sha256):
        parser.error("Expected a 64-digit SHA-256")
    if not 1 <= args.jobs <= 64:
        parser.error("--jobs must be between 1 and 64")
    if args.size_mib is not None:
        args.size_bytes = args.size_mib * MIB
    if args.size_bytes is not None and (not online.ROOT_MIN <= args.size_bytes <= online.ROOT_MAX
                                        or args.size_bytes % staged.BLOCK):
        parser.error("Select a partition of 40 to 512 GiB in whole 4096-byte blocks")
    return args


def main():
    require(sys.platform == "linux", "Run on Linux or use windows/Build.ps1 with WSL2")
    import fcntl

    args = arguments()
    require(os.geteuid() != 0, "Stage as a normal user, without sudo")
    os.umask(0o077)
    # Separate engines must never reuse each other's cached outputs.
    work = args.work_dir.resolve() / args.sha256.lower()
    work.mkdir(mode=0o700, parents=True, exist_ok=True)
    require(online.output("stat", "-f", "-c", "%T", work) in ("ext2/ext3", "xfs", "btrfs"),
            "Use a native ext4, XFS or Btrfs workspace for Unix permissions and links")
    require(not work.is_symlink() and work.stat().st_uid == os.geteuid() and not work.stat().st_mode & 0o077,
            "Use a private workspace owned by the staging user")
    with (work / ".lock").open("a") as lock, tempfile.TemporaryDirectory(dir=work) as name:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise RuntimeError("Another build is using this workspace") from None
        tmp = Path(name)
        extract(args.image.resolve(), args.sha256, tmp)
        terms = online.engine("fetch", "--cache", tmp / "preview", preview=True)
        if args.size_bytes is None:
            print("27.3 catalog and license available. No license acceptance, full download or target write.")
            return
        size = args.size_bytes
        out = work / "out"
        os.environ["TMPDIR"] = str(tmp)
        print(f"Workspace free: {shutil.disk_usage(work).free // GIB} GiB.")
        if args.windows_path:
            print("Check the actual Windows host free space too.")
        # Build unprivileged, before accepting terms or downloading macOS.
        online.run("bash", Path(__file__).resolve().with_name("build-menu.sh"), tmp)
        password = online.review(terms)
        prepare_output(out)
        print(f"Compiler job budget: {args.jobs}. Progress counts binaries, which vary in size.")
        online.build(work / "cache", out, size, terms, password, jobs=args.jobs)
        print("Checking the system volume, Preboot and boot files...")
        staged.place_menu(out, tmp / "start-menu.efi")
        staged.finish(out, size)
        print("Staged. No target partition has been modified.")
        print(online.output("wslpath", "-w", out) if args.windows_path else out)


if __name__ == "__main__":
    try:
        main()
    except (KeyboardInterrupt, EOFError):
        sys.exit("Staging cancelled.")
    except (OSError, RuntimeError, subprocess.CalledProcessError, tarfile.TarError) as error:
        sys.exit(str(error))
