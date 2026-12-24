"""Linux integration test on a new, private loop image. Takes no disk device argument."""
import argparse
from contextlib import contextmanager
import errno
import json
import os
from pathlib import Path
import re
import shutil
import tempfile
from unittest.mock import patch

import installer as online
from installer import MIB, output, require, run
import partition as p
import staged
import start
from test_partition import simulated_boot
from partition_fixture import SIZE


@contextmanager
def mounted_image(root):
    image = root / "test.img"
    with image.open("xb") as f:
        f.truncate(1024 * MIB)
    run("sgdisk", "-n", "1:2048:+160M", "-t", "1:ef00", "-n", "2:0:+32M", "-t", "2:8300",
        "-a", "1", "-n", f"3:{193 * 2048}:+{SIZE // 512}", "-t", "3:af0a", "-c", "3:ANATHEMA", image)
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


def cut_and_retry(fixture, target, esp, installed):
    """Reinstall once more, lose the power in the middle of the write, then start again."""
    write = p.write_verified

    def half(src, dst, size, digest):
        src.seek(0)
        dst.seek(0)
        dst.write(src.read(size // 2 // staged.BLOCK * staged.BLOCK))
        os.fsync(dst.fileno())
        raise OSError("power")

    def refused(words, **options):
        try:
            p.plan(target, esp, **options)
        except RuntimeError as error:
            require(words in str(error), str(error))
        else:
            raise RuntimeError("The half-written partition was offered")

    refused("No unfinished installation", retry=True)
    with (fixture / "apfs.img").open("rb") as src:
        receipt, files = staged.verify(fixture, src, installed.size)
        with patch.object(p, "write_verified", half), \
                patch("builtins.input", return_value=f"REINSTALL {target} {installed.guid} {installed.prior.installation.volume}"):
            try:
                p.install(installed, src, receipt, files)
            except OSError as error:
                require(str(error) == "power", str(error))
        require(len(list(esp.glob("ana-*"))) == 1, "Expected the record of the unfinished installation")
        refused("cut off", reinstall=True)
        refused("--retry")
        again = p.plan(target, esp, retry=True)
        # Both fixtures have the same loader, so that one counts as the new one already.
        require(dict(again.boot_state) == {"anathema": "old", "EFI/Anathema": "new"}, "Wrong boot files after the cut")
        require(p.write_verified is write, "Test left its patch behind")
        with patch("builtins.input", return_value=f"RETRY {target} {again.guid}"):
            p.install(again, src, receipt, files)
    require(not list(esp.glob("ana-*")), "Temporary folder left on the ESP")
    done = p.plan(target, esp, reinstall=True, first="")
    old = done.prior.installation.volume
    require(old == receipt["volume_uuid"], "Wrong APFS after the retry")
    # A reinstall goes on as usual after that. It also leaves the replacement for the smoke boot.
    with (fixture / "replacement/apfs.img").open("rb") as src:
        receipt, files = staged.verify(fixture / "replacement", src, done.size)
        with patch("builtins.input", return_value=f"REINSTALL {target} {done.guid} {old}"):
            p.install(done, src, receipt, files)
    return receipt


def run_loop_test(fixture, export):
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

            cfg = root / "other.cfg"
            cfg.write_text("serial --unit=0 --speed=115200\nterminal_output serial\necho ANATHEMA_TEST_OTHER\nhalt\n")
            other = esp / sentinels[1]
            run("grub-mkstandalone", "-O", "x86_64-efi", "--locales=", "--fonts=", "--modules=serial terminal halt",
                "-o", other, f"boot/grub/grub.cfg={cfg}")
            fingerprints = {path: staged.sha256(esp / path) for path in sentinels}
            simulated_boot(root / "vars", before["parts"][0]["uuid"])

            # Only the test supplies transport, firmware and the smaller size. Keep real GPT,
            # filesystem, mount, sysfs, disk sequence, exclusive open and flush checks.
            def test_disk(device):
                require(device == target, "Wrong test partition")
                check_backing()
                return Path(loop).name

            def test_output(*args):
                if args[0] != "lsblk":
                    return output(*args)
                report = json.loads(output(*args, loop))
                disk, = report["blockdevices"]
                require(disk["type"] == "loop" and disk["name"] == Path(loop).name, "Unexpected test disk")
                disk.update(type="disk", tran="nvme", serial="fixture")
                return json.dumps(report)

            firmware = root / "SecureBoot"
            firmware.write_bytes(bytes(5))
            with patch.object(start, "VARS", root / "vars"), patch.object(p, "disk_name", test_disk), patch.object(p, "SECURE_BOOT", firmware), \
                    patch.object(online, "ROOT_MIN", 640 * MIB), patch.object(online, "output", test_output):
                # Exercise both gates through the actual plan, before it could offer a target.
                def with_clone(*args):
                    data = test_output(*args)
                    if args[0] != "lsblk":
                        return data
                    report = json.loads(data)
                    disk, = report["blockdevices"]
                    report["blockdevices"].append(dict(disk, name="clone", serial="another"))
                    return json.dumps(report)

                for refusal, mock in (("Disconnect the clone", patch.object(online, "output", with_clone)),
                                      ("damaged GPT", patch.object(p.gptcheck, "check", side_effect=RuntimeError("damaged GPT")))):
                    with mock:
                        try:
                            p.plan(target, esp, first="")
                        except RuntimeError as error:
                            require(refusal in str(error), str(error))
                        else:
                            raise RuntimeError(f"Missing refusal: {refusal}")
                default = p.plan(target, esp, first="")
                require(default.menu.settings.startswith("default=other"), "Default must be other")
                if export:
                    export.with_suffix(".cfg").write_bytes(default.menu.settings.encode())
                selected = p.plan(target, esp, first="macos")
                with p.exclusive(selected):
                    try:
                        with p.exclusive(selected):
                            raise RuntimeError("A second exclusive open succeeded")
                    except OSError as error:
                        require(error.errno == errno.EBUSY, "Expected EBUSY on the claimed partition")
                with (fixture / "apfs.img").open("rb") as src:
                    receipt, files = staged.verify(fixture, src, selected.size)
                    with patch("builtins.input", return_value=f"ERASE {target} {selected.guid}"):
                        # Simulate a full variable store after Boot0000, just before BootOrder.
                        write = start.write

                        def reject_order(key, value):
                            if key == "BootOrder":
                                raise OSError("firmware full")
                            write(key, value)

                        with patch.object(start, "write", reject_order):
                            try:
                                p.install(selected, src, receipt, files)
                            except OSError as error:
                                require(str(error) == "firmware full", str(error))
                            else:
                                raise RuntimeError("Installation ignored firmware failure")
                        start.verify(selected.menu.before)
                        with open(target, "rb") as blank:
                            p.require_blank(blank, selected.size)
                        require(not list(esp.glob("ana-*")), "Temporary boot files left behind")
                        print("Firmware refusal restored the original variables and left every target byte zero.")
                        p.install(selected, src, receipt, files)
                try:
                    p.plan(target, esp)
                except RuntimeError as error:
                    require(any(word in str(error) for word in ("signature", "unformatted", "contains data")), str(error))
                else:
                    raise RuntimeError("The written volume was offered again")
                # A real xboot run leaves logs even if it stops before kernel load.
                (esp / "anathema/firmware-acpi").mkdir()
                for path in ("boot.log", "kernel-prev.log", "firmware-acpi/DSDT.aml", "firmware-acpi/SSDT-2-OEM.aml"):
                    log = esp / "anathema" / path
                    log.write_bytes(b"previous boot")
                    receipt["boot"]["anathema/" + path] = staged.sha256(log)
                prior = p.plan(target, esp, reinstall=True, first="")
                old = prior.prior.installation.volume
                require(old == receipt["volume_uuid"], "Installed UUID mismatch")
                old_files = receipt["boot"]
                replacement = fixture / "replacement"
                with (replacement / "apfs.img").open("rb") as src:
                    receipt, files = staged.verify(replacement, src, prior.size)
                    require(old != receipt["volume_uuid"], "Need two distinct APFS fixtures")
                    with patch("builtins.input", return_value=f"REINSTALL {target} {prior.guid} {old}"):
                        p.install(prior, src, receipt, files)
                after = p.plan(target, esp, reinstall=True, first="")
                require(after.prior.installation.volume == receipt["volume_uuid"], "Wrong APFS after reinstall")
                backup, = esp.glob("anathema-previous-*")
                for path, digest in old_files.items():
                    require(staged.sha256(backup / path) == digest, "Archived EFI file changed")
                receipt = cut_and_retry(fixture, target, esp, after)
            require((esp / staged.SETTINGS).read_text() == selected.menu.settings, "Retry lost start choice")
            check_backing()
            require(online.gpt(loop) == before, "GPT changed")
            require(staged.sha256(Path(loop + "p2")) == neighbor, "Neighbor changed")
            for path in sentinels:
                require(staged.sha256(esp / path) == fingerprints[path], "Existing EFI file changed")
            for path, digest in receipt["boot"].items():
                require(staged.sha256(esp / path) == digest, "Published EFI file changed")
            print("Fresh install, repeat refusal, reinstall, retry after a cut, APFS readback, GPT, neighbor and EFI sets passed.")
        if export:
            # Export only after the private ESP is unmounted and the loop device detached.
            with (root / "test.img").open("rb") as src, export.open("xb") as dst:
                shutil.copyfileobj(src, dst, 4 * MIB)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("--export", type=Path, help="new regular image file for the EFI smoke test")
    args = parser.parse_args()
    require(os.geteuid() == 0, "Run as root with the generated fixture directory")
    run_loop_test(args.fixture, args.export)
