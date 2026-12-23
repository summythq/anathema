"""Generate disposable APFS test data with the checkout's Linux media tool."""
import argparse
from pathlib import Path
import struct
import subprocess
import uuid

import previous
import staged


# Same partial final MiB as a 75 GB partition rounded up to an APFS block.
SIZE = (640 << 20) + 147 * staged.BLOCK


def make_used(fresh, used, xid=1):
    """The fixture as macOS leaves it after its first start, seen on 26C5056a: VM and Update beside our two volumes, and
    a block zero whose counters have moved on since the checkpoint."""
    subprocess.run(["cp", "--sparse=always", fresh, used], check=True)
    with used.open("r+b") as f:
        def get(number):
            return bytearray(staged.block(f, number, SIZE))

        def put(number, data):
            data[:8] = staged.checksum(data)
            f.seek(number * staged.BLOCK)
            f.write(data)

        nx = get(2)
        leaf_at, = struct.unpack_from("<Q", get(struct.unpack_from("<Q", nx, 160)[0]), 48)
        leaf = get(leaf_at)
        table, = struct.unpack_from("<H", leaf, 42)
        preboot = get(struct.unpack_from("<Q", leaf, staged.BLOCK - 40 - 32 + 8)[0])
        for index, (name, role, by) in enumerate([(b"VM", 0x8, b"apfs_boot_util (3288.60.11.0.1)"),
                                                  (b"Update", 0xc0, b"com.apple.Mobi (3288.60.11.0.1)")], 2):
            oid, at = 5000 + index, SIZE // staged.BLOCK - 8 + index
            f.seek(at * staged.BLOCK)
            assert not any(f.read(staged.BLOCK))
            struct.pack_into("<QQ", preboot, 8, oid, xid)
            struct.pack_into("<I", preboot, 36, index)
            struct.pack_into("<H", preboot, 964, role)
            preboot[240:256] = uuid.uuid4().bytes
            preboot[272:304] = by.ljust(32, b"\0")
            preboot[704:960] = name.ljust(256, b"\0")
            put(at, preboot)
            struct.pack_into("<HH", leaf, 56 + 4 * index, 16 * index, 16 * (index + 1))
            struct.pack_into("<QQ", leaf, 56 + table + 16 * index, oid, xid)
            struct.pack_into("<IIQ", leaf, staged.BLOCK - 40 - 16 * (index + 1), 0, staged.BLOCK, at)
            struct.pack_into("<Q", nx, 184 + 8 * index, oid)
        struct.pack_into("<I", nx, 180, 100)     # as on a real disk. This small image has slots for two
        struct.pack_into("<I", leaf, 36, 4)
        put(leaf_at, leaf)
        put(2, nx)
        nx[984] ^= 5
        put(0, nx)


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
    make_used(root / "apfs.img", root / "used.img")
    for name in ("apfs.img", "single.img", "used.img"):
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
