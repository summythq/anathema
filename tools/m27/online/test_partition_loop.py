"""Linux integration test on a new, private loop image. Takes no disk device argument."""
from contextlib import contextmanager
import errno
import json
import os
from pathlib import Path
import re
import sys
import tempfile
from unittest.mock import patch

import installer as online
from installer import MIB, output, require, run
import partition as p
import staged


@contextmanager
def mounted_image(root):
    image = root / "test.img"
    with image.open("xb") as f:
        f.truncate(1024 * MIB)
    run("sgdisk", "-n", "1:2048:+160M", "-t", "1:ef00", "-n", "2:0:+32M", "-t", "2:8300",
        "-n", "3:0:+640M", "-t", "3:af0a", "-c", "3:ANATHEMA", image)
    run("mformat", "-i", f"{image}@@{MIB}", "-F", "-T", str(160 * 2048), "-H", "2048", "::")
    with image.open("r+b") as f:
        f.seek(161 * MIB)
        f.write(b"neighbor")
        f.seek(193 * MIB - 8)
        f.write(b"neighbor")
    loop = output("losetup", "--find", "--show", "--partscan", image)
    require(re.fullmatch(r"/dev/loop\d+", loop), "Unexpected loop path")

    def check_backing():
        require(output("losetup", "--noheadings", "--output", "BACK-FILE", loop) == str(image),
                "Loop is not backed by our private file")

    check_backing()
    try:
        run("udevadm", "settle")
        esp = root / "efi"
        esp.mkdir()
        run("mount", "-t", "vfat", "-o", "nodev,nosuid,noexec", loop + "p1", esp)
        try:
            yield loop, esp, check_backing
        finally:
            run("umount", esp)
    finally:
        check_backing()
        run("losetup", "--detach", loop)


def run_loop_test(fixture):
    with tempfile.TemporaryDirectory() as name:
        root = Path(name)
        with mounted_image(root) as (loop, esp, check_backing):
            target = loop + "p3"
            before = online.gpt(loop)
            neighbor = staged.sha256(Path(loop + "p2"))
            sentinels = ["EFI/BOOT/BOOTX64.EFI", "EFI/debian/grubx64.efi", "EFI/Microsoft/Boot/bootmgfw.efi"]
            for path in sentinels:
                (esp / path).parent.mkdir(parents=True)
                (esp / path).write_bytes(b"preserved")

            # Only the test supplies transport, firmware and the smaller size. Keep real GPT,
            # filesystem, mount, sysfs, disk sequence, exclusive open and flush checks.
            def test_disk(device):
                require(device == target, "Wrong test partition")
                check_backing()
                return Path(loop).name

            def test_output(*args):
                value = output(*args)
                if args[0] != "lsblk":
                    return value
                report = json.loads(value)
                disk, = report["blockdevices"]
                require(disk["type"] == "loop" and disk["name"] == Path(loop).name, "Unexpected test disk")
                disk.update(type="disk", tran="nvme", serial="fixture")
                return json.dumps(report)

            firmware = root / "SecureBoot"
            firmware.write_bytes(bytes(5))
            with patch.object(p, "disk_name", test_disk), patch.object(p, "SECURE_BOOT", firmware), \
                    patch.object(online, "ROOT_MIN", 640 * MIB), patch.object(online, "output", test_output):
                selected = p.plan(target, esp)
                with p.exclusive(selected):
                    try:
                        with p.exclusive(selected):
                            raise RuntimeError("A second exclusive open succeeded")
                    except OSError as error:
                        require(error.errno == errno.EBUSY, "Expected EBUSY on the claimed partition")
                with (fixture / "apfs.img").open("rb") as src:
                    receipt, files = staged.verify(fixture, src, selected.size)
                    with patch("builtins.input", return_value=f"ERASE {target} {selected.guid}"):
                        p.install(selected, src, receipt, files)
                try:
                    p.plan(target, esp)
                except RuntimeError as error:
                    require("signature" in str(error) or "unformatted" in str(error), str(error))
                else:
                    raise RuntimeError("The written volume was offered again")
            check_backing()
            require(online.gpt(loop) == before, "GPT changed")
            require(staged.sha256(Path(loop + "p2")) == neighbor, "Neighbor changed")
            for path in sentinels:
                require((esp / path).read_bytes() == b"preserved", "Existing EFI file changed")
            for path, digest in receipt["boot"].items():
                require(staged.sha256(esp / path) == digest, "Published EFI file changed")
            print("Exclusive open, APFS readback, GPT, neighbor, FAT32 EFI and repeat refusal passed.")


if __name__ == "__main__":
    require(len(sys.argv) == 2 and os.geteuid() == 0, "Run as root with the generated fixture directory")
    run_loop_test(Path(sys.argv[1]))
