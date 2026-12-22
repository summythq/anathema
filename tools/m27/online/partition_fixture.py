"""Generate disposable APFS test data with the checkout's Linux media tool."""
import argparse
from pathlib import Path
import subprocess
import uuid

import previous
import staged


# Same partial final MiB as a 75 GB partition rounded up to an APFS block.
SIZE = (640 << 20) + 147 * staged.BLOCK


def make_fixture(media, root, xboot):
    root.mkdir()
    identity = str(uuid.uuid4())
    (root / "volume-uuid").write_text(identity + "\n")
    # Above 512 MiB the writer creates both the system and Preboot volumes.
    subprocess.run([media, "apfs-mkfs", root / "apfs.img", "--blocks", str(SIZE // staged.BLOCK),
                    "--uuid", identity, "--demo"], check=True)
    subprocess.run([media, "apfs-mkfs", root / "single.img", "--blocks", "32768",
                    "--uuid", identity, "--preboot", "no"], check=True)
    support = root / "esp/anathema"
    support.mkdir(parents=True)
    for name in staged.SUPPORT:
        (support / name).write_text(f"fixture {name}")
    (support / "xargs.txt").write_text(f"rd=uuid boot-uuid={identity.upper()}")
    (support / "xcpu.txt").write_text("fma avx\n")
    loader = root / "esp/EFI/BOOT/BOOTX64.EFI"
    loader.parent.mkdir(parents=True)
    loader.write_bytes(xboot.read_bytes())
    staged.finish(root, SIZE)
    # Keep both superblocks and the map consistent, but declare a third volume.
    # Windows tests extend this prefix in a temporary file, never the real fixture.
    with (root / "apfs.img").open("rb") as src:
        nx = bytearray(staged.block(src, 0, SIZE))
        nx[200:208] = (12345).to_bytes(8, "little")
        nx[:8] = staged.checksum(nx)
        (root / "extra-volume.prefix").write_bytes(nx + staged.block(src, 1, SIZE) + nx)
    # Windows and Linux must select the same checkpoint and all the same volumes.
    for name in ("apfs.img", "single.img"):
        path = root / name
        with path.open("rb") as src:
            old = previous.installed(src, path.stat().st_size)
            (root / (name + ".identity")).write_text(f"{old.volume}:{old.fingerprint}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("media", type=Path)
    parser.add_argument("xboot", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    make_fixture(args.media.resolve(), args.destination, args.xboot)
    make_fixture(args.media.resolve(), args.destination / "replacement", args.xboot)
