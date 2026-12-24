"""Partition-only tests. Set ANATHEMA_TEST_FIXTURE to partition_fixture.py's output."""
from contextlib import nullcontext
from dataclasses import replace
import hashlib
import io
import os
from pathlib import Path
import shutil
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch
from uuid import UUID, uuid4

import gptcheck
import installer as online
import partition as p
import previous
import staged
import start
import unfinished
from partition_fixture import SIZE, gpt_image, sign_header


def simulated_boot(folder, guid):
    folder.mkdir()
    hd = struct.pack("<BBHIQQ16sBB", 4, 1, 42, 1, 2048, 160 * 2048, UUID(str(guid)).bytes_le, 2, 2)
    path = "\\EFI\\debian\\grubx64.efi\0".encode("utf-16-le")
    nodes = hd + struct.pack("<BBH", 4, 4, len(path) + 4) + path + b"\x7f\xff\x04\0"
    option = struct.pack("<IH", 1, len(nodes)) + "Debian\0".encode("utf-16-le") + nodes
    (folder / ("Boot0001" + start.GLOBAL)).write_bytes(struct.pack("<I", 7) + option)
    (folder / ("BootOrder" + start.GLOBAL)).write_bytes(struct.pack("<IH", 7, 1))


class MenuTests(unittest.TestCase):
    def test_menu_plan_and_rollback(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(start, "VARS", Path(tmp) / "vars"):
            root, guid = Path(tmp), str(uuid4())
            simulated_boot(start.VARS, guid)
            fallback = root / "EFI/BOOT/BOOTX64.EFI"
            fallback.parent.mkdir(parents=True)
            fallback.write_bytes(b"unknown")
            loader = root / "EFI/debian/grubx64.efi"
            loader.parent.mkdir()
            loader.write_bytes(b"MZother")
            with patch("builtins.input", return_value=""):
                default = start.plan(root, guid, "1:2048:327680")
            self.assertEqual(default.after["BootOrder"][4:], b"\1\0\0\0")
            mac = start.plan(root, guid, "1:2048:327680", "macos")
            self.assertEqual(mac.after["BootOrder"][4:], b"\0\0\1\0")
            self.assertIn("part=" + UUID(guid).bytes_le.hex(), mac.settings)
            self.assertEqual(start.plan(root, guid, "1:2048:327680", "", mac.settings), mac)
            self.assertEqual(start.parse_settings(mac.settings.replace("Debian", "D" * 64).encode())[1], "D" * 64)
            start.verify(mac.before)
            def simulate_write(name, data):
                path = start.VARS / (name + start.GLOBAL)
                path.write_bytes(data) if data else path.unlink()
            with patch.object(start, "write", simulate_write), self.assertRaisesRegex(RuntimeError, "cut"):
                with start.arranged(mac):
                    start.verify(mac.after)
                    raise RuntimeError("cut")
            start.verify(mac.before)
            self.assertEqual(fallback.read_bytes(), b"unknown")
            with self.assertRaisesRegex(RuntimeError, "checked ESP"):
                start.plan(root, guid, "1:2048:327681", "other")
            loader.unlink()
            with self.assertRaisesRegex(RuntimeError, "other loader"):
                start.plan(root, guid, "1:2048:327680", "")


XBOOT = b"MZ...anathema-xboot: loader" + r"\anathema\xkernel".encode("utf-16-le")


class ProofTests(unittest.TestCase):
    def test_update_and_switches_are_bound_to_previous_system(self):
        old = previous.Installation(str(uuid4()), "a" * 64)
        esp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        loader = esp / staged.LOADER
        loader.parent.mkdir(parents=True)
        loader.write_bytes(XBOOT)
        backup = loader.with_suffix(".EFI.prev")
        backup.write_bytes(XBOOT)
        support = esp / "anathema"
        support.mkdir()
        for name in ("xkernel", "xkc.bin", "xkc.bin.prev", "xkernel.new", "update-undo"):
            (support / name).write_bytes(b"data")
        for name in ("watchdog", "xreport", "xpatch-amd", "xbootlog", "no-usb-map", "xcpu.txt.prev-absent"):
            (support / name).touch()
        for name in ("xargs.txt", "xargs.txt.prev", "xargs-try.txt"):
            (support / name).write_text(f'rd=uuid boot-uuid="{old.volume}" anathema.update=1')
        (support / "wanted-build.txt").write_bytes(b"26C62\n")
        for filename in ("drivers/Some.kext.tar.prev", "wanted/manifest.json.sig.new"):
            (support / filename).parent.mkdir()
            (support / filename).write_bytes(b"proof")
        extra = support / "wanted/personal.tar"
        extra.write_bytes(b"keep")
        with self.assertRaisesRegex(RuntimeError, "Unexpected file"):
            previous.evidence(esp, old, None)
        extra.unlink()
        proof = previous.evidence(esp, old, None)
        self.assertEqual(len(proof.files), 19)
        self.assertEqual(unfinished.fold(proof.files, "anathema"),
                         unfinished.fold(unfinished.tree(support, "anathema").items(), "anathema"))
        (support / "xreport").write_bytes(b"1")
        self.assertNotEqual(proof, previous.evidence(esp, old, None))
        for extra in ("personal.prev", "xkernel.prev.new", "update-other", "xreport2"):
            (support / extra).write_bytes(b"keep")
            with self.assertRaisesRegex(RuntimeError, "Unexpected file"):
                previous.evidence(esp, old, None)
            (support / extra).unlink()
        firmware = support / "firmware-acpi"
        firmware.mkdir()
        (firmware / "notes.txt").write_text("keep")
        with self.assertRaisesRegex(RuntimeError, "firmware directory"):
            unfinished.tree(support, "anathema")
        (firmware / "notes.txt").unlink()
        backup.write_bytes(b"MZ foreign")
        with self.assertRaisesRegex(RuntimeError, "Unrecognized previous"):
            previous.evidence(esp, old, None)
        backup.unlink()
        (support / "xargs-try.txt").write_text(f"rd=uuid boot-uuid={uuid4()}")
        with self.assertRaisesRegex(RuntimeError, "Previous boot UUID"):
            previous.evidence(esp, old, None)


class PlanTests(unittest.TestCase):
    def setUp(self):
        self.target = "/dev/nvme0n1p3"
        self.mount = {"id": 12, "target": "/boot/efi", "maj:min": "259:1", "fstype": "vfat",
                      "fsroot": "/", "options": "rw,nosuid,nodev"}
        self.disk = {"type": "disk", "tran": "nvme", "size": 80 << 30, "serial": "test-123",
                     "name": "nvme0n1", "pttype": "gpt", "ptuuid": str(uuid4()), "fstype": None,
                     "log-sec": 512, "rm": False, "ro": False, "hotplug": False, "children": []}
        self.table = {"id": self.disk["ptuuid"].upper(), "first": 34, "last": self.disk["size"] // 512 - 34, "parts": []}
        for number, start, mib, kind in [(1, 1, 256, p.ESP), (2, 257, 4096, str(uuid4()).upper()),
                                         (3, 4353, 40960, p.APFS)]:
            name = "ANATHEMA" if number == 3 else "keep"
            identity = str(uuid4())
            self.table["parts"].append({"num": number, "start": start * 2048, "size": mib * 2048,
                                        "type": kind, "uuid": identity.upper(), "name": name})
            self.disk["children"].append({
                "name": f"nvme0n1p{number}", "type": "part", "size": mib << 20,
                "start": start * 2048, "parttype": kind.lower(), "partuuid": identity,
                "partlabel": name, "partflags": None, "maj:min": f"259:{number}", "ro": False,
                "pttype": None, "mountpoints": [["/boot/efi"], ["/"], [None]][number - 1],
                "fstype": ["vfat", "ext4", None][number - 1], "fsver": "FAT32" if number == 1 else None,
            })

    def select(self):
        return p.validate(self.disk, self.table, self.target, self.mount, 78)

    def test_attached_clone_or_repeated_serial(self):
        other = dict(self.disk, name="sdb", serial="different", ptuuid=str(uuid4()))
        p.unique_disk(self.disk, [self.disk, other])
        with self.assertRaisesRegex(RuntimeError, "Disconnect the clone"):
            p.unique_disk(self.disk, [self.disk, dict(other, ptuuid=self.disk["ptuuid"].upper())])
        with self.assertRaisesRegex(RuntimeError, "not unique"):
            p.unique_disk(self.disk, [self.disk, dict(other, serial=" TEST-123 ")])

    def test_explicit_device(self):
        self.assertEqual(p.disk_name("/dev/sdaa12"), "sdaa")
        self.assertEqual(p.disk_name("/dev/nvme10n11p3"), "nvme10n11")
        for bad in ("/dev/sda", "/dev/nvme0n1", "/dev/loop0p3", "/dev/sda0", "/dev/dm-1",
                    "/dev/sda3/../sda", "/tmp/file", "/dev/sda01"):
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                p.disk_name(bad)

    def test_one_target_next_to_a_mounted_os(self):
        selected = self.select()
        with patch.dict(self.disk["children"][2], pttype="gpt", ptuuid=self.disk["ptuuid"]):
            self.assertEqual(self.select(), selected)
        self.assertEqual(selected.size, online.ROOT_MIN)
        self.assertEqual(selected.guid, self.table["parts"][2]["uuid"])
        self.assertEqual(selected.esp_guid, self.table["parts"][0]["uuid"])
        self.assertEqual(selected.start, 4353 * 2048)
        for self.target in ("/dev/nvme0n1p1", "/dev/nvme0n1p2", "/dev/nvme0n1p4"):
            with self.assertRaises(RuntimeError):
                self.select()

    def test_refuse_stale_neighbor_or_disk(self):
        neighbor = self.disk["children"][1]
        with patch.dict(neighbor, size=neighbor["size"] + p.MIB), self.assertRaisesRegex(RuntimeError, "extent"):
            self.select()
        with patch.dict(self.table, id=str(uuid4())), self.assertRaisesRegex(RuntimeError, "disk identity"):
            self.select()
        with patch.dict(self.disk, children=self.disk["children"][::2]), self.assertRaisesRegex(RuntimeError, "lists"):
            self.select()

    def test_refuse_unsafe_or_stale_identity(self):
        for obj, changed in [
            (self.disk, {"tran": "usb", "type": "loop", "pttype": "dos", "rm": True, "ro": True,
                         "hotplug": True, "log-sec": 4096, "serial": " ", "ptuuid": None}),
            (self.disk["children"][2], {"partuuid": str(uuid4()), "start": 0, "partlabel": "data",
                                        "ro": True, "mountpoints": ["/srv"], "fstype": "crypto_LUKS",
                                        "pttype": "gpt", "children": [{"type": "lvm"}], "partflags": "0x1"}),
            (self.disk["children"][0], {"fsver": "FAT16", "fstype": "ext4", "ro": True,
                                        "parttype": p.APFS, "mountpoints": ["/mnt"]}),
            (self.mount, {"maj:min": "8:1", "fsroot": "/EFI", "options": "ro", "fstype": "ext4"}),
            (self.table["parts"][2], {"start": 2048, "type": p.ESP, "name": "recovery", "attrs": "RequiredPartition",
                                       "size": 123, "uuid": self.table["parts"][1]["uuid"]}),
        ]:
            for key, value in changed.items():
                with self.subTest(field=key, value=value), patch.dict(obj, {key: value}), self.assertRaises(RuntimeError):
                    self.select()

    def test_partition_size_and_alignment(self):
        for size in (online.ROOT_MIN + 4096, 75000000512):
            self.disk["children"][2]["size"] = size
            self.table["parts"][2]["size"] = size // 512
            self.assertEqual(self.select().size, size)
        for size in (online.ROOT_MIN - 4096, online.ROOT_MAX + 4096, online.ROOT_MIN + 512):
            self.disk["children"][2]["size"] = size
            self.table["parts"][2]["size"] = size // 512
            with self.assertRaises(RuntimeError):
                self.select()

    def test_only_explicit_reinstall_accepts_unmounted_apfs(self):
        part = self.disk["children"][2]
        part.update(fstype="apfs", partlabel="Basic data partition")
        self.table["parts"][2]["name"] = part["partlabel"]
        with self.assertRaisesRegex(RuntimeError, "unformatted"):
            self.select()
        args = self.disk, self.table, self.target, self.mount, 78
        self.assertEqual(p.validate(*args, reinstall=True).target, self.target)
        for key, value in {"fstype": "ntfs", "ro": True, "mountpoints": ["/mnt"],
                           "children": [{"type": "lvm"}], "partflags": "0x1"}.items():
            with self.subTest(key=key), patch.dict(part, {key: value}), self.assertRaises(RuntimeError):
                p.validate(*args, reinstall=True)
        with self.assertRaisesRegex(RuntimeError, "requires --reinstall"):
            p.plan(self.target, Path("/boot/efi"), previous_args=Path("xargs.txt"))

    def test_refuse_occupied_efi_paths_or_low_space(self):
        with tempfile.TemporaryDirectory() as name:
            esp = Path(name)
            (esp / "EFI").mkdir()
            p.check_esp(esp, {})
            with patch.object(shutil, "disk_usage") as space:
                space.return_value.free = 1
                with self.assertRaisesRegex(RuntimeError, "EFI needs"):
                    p.check_esp(esp, {"loader": Path(__file__)})
            for path in (esp / "AnaThema", esp / "EFI/ANATHEMA"):
                path.touch()
                with self.assertRaisesRegex(RuntimeError, "Existing"):
                    p.check_esp(esp, {})
                path.unlink()


@unittest.skipUnless(sys.platform == "linux", "Linux file and mount operations")
class WriteTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        self.esp = root / "esp"
        for path in ("EFI/BOOT/BOOTX64.EFI", "EFI/Microsoft/Boot/bootmgfw.efi", "EFI/debian/grubx64.efi"):
            file = self.esp / path
            file.parent.mkdir(parents=True)
            file.write_bytes(b"keep")
        self.data = b"test" * (p.CHUNK // 4 + 1024)
        self.src = io.BytesIO(self.data)
        self.dst = (root / "target").open("w+b", buffering=0)
        self.addCleanup(self.dst.close)
        self.dst.truncate(len(self.data))
        self.files = {"anathema/xkernel": root / "kernel", staged.LOADER: root / "loader"}
        for name, file in self.files.items():
            file.write_text(name)
        self.receipt = {"sha256": hashlib.sha256(self.data).hexdigest(), "volume_uuid": str(uuid4()),
                        "boot": {name: staged.sha256(file) for name, file in self.files.items()}}
        self.selected = p.Plan("sda", "test", str(uuid4()), 2, "/dev/sda4", "8:4", str(uuid4()),
                               2048, len(self.data), self.esp, p.device_id(self.esp.stat().st_dev), str(uuid4()), 1)
        self.phrase = f"ERASE /dev/sda4 {self.selected.guid}"
        # Exercise the real copy, readback and publish using private regular files only.
        self.prompt = self.enterContext(patch("builtins.input", return_value=self.phrase))
        self.discover = self.enterContext(patch.object(p, "plan", return_value=self.selected))
        self.opened = self.enterContext(patch.object(p, "exclusive", return_value=nullcontext(self.dst)))
        self.enterContext(patch.object(p, "check_open_target"))
        self.flush = self.enterContext(patch("fcntl.ioctl"))
        self.printed = self.enterContext(patch("builtins.print"))

    def run_install(self):
        p.install(self.selected, self.src, self.receipt, self.files)

    def assert_unfinished(self):
        """A write was started and did not end: one folder with the record is left, for the retry."""
        folder, = self.esp.glob("ana-*")
        record = unfinished.read(folder)
        self.assertEqual(record.target(), self.selected.ident())
        self.assertEqual(record.sha256, self.receipt["sha256"])
        self.assert_neighbors()
        return record

    def assert_neighbors(self):
        for path in ("EFI/BOOT/BOOTX64.EFI", "EFI/Microsoft/Boot/bootmgfw.efi", "EFI/debian/grubx64.efi"):
            self.assertEqual((self.esp / path).read_bytes(), b"keep")

    def assert_preserved(self):
        for path in ("EFI/BOOT/BOOTX64.EFI", "EFI/Microsoft/Boot/bootmgfw.efi", "EFI/debian/grubx64.efi"):
            self.assertEqual((self.esp / path).read_bytes(), b"keep")
        self.assertFalse(list(self.esp.glob("ana-*")))

    def assert_untouched(self):
        self.dst.seek(0)
        self.assertEqual(self.dst.read(), bytes(len(self.data)))
        self.assertFalse((self.esp / "anathema").exists())
        self.assertFalse((self.esp / staged.LOADER).exists())
        self.assert_preserved()

    def test_write_and_verify_exact_bytes_and_efi(self):
        self.run_install()
        self.flush.assert_called_once_with(self.dst.fileno(), 0x1261)
        self.dst.seek(0)
        self.assertEqual(self.dst.read(), self.data)
        for name in self.files:
            self.assertEqual((self.esp / name).read_text(), name)
        self.assert_preserved()

    def test_cancellation_never_opens_target(self):
        self.prompt.return_value = self.phrase.upper() + " "
        with self.assertRaisesRegex(RuntimeError, "Cancelled"):
            self.run_install()
        self.opened.assert_not_called()
        self.assert_untouched()

    def test_default_cli_only_plans(self):
        argv = ["partition.py", "--target", self.selected.target, "--esp", str(self.esp)]
        with patch.object(os, "geteuid", return_value=0), patch.object(os, "umask"), \
                patch.object(sys, "argv", argv):
            p.main()
            self.assertIn(f"--size-bytes {self.selected.size}", str(self.printed.call_args))
            argv.extend(["--stage", str(self.esp)])
            (self.esp / "apfs.img").write_bytes(b"synthetic")
            with patch.object(staged, "verify", return_value=(self.receipt, self.files)) as verify:
                p.main()
                verify.assert_called_once()
            self.prompt.assert_not_called()
            self.opened.assert_not_called()
            self.assert_untouched()

    def prepare_reinstall(self, external=False):
        old = previous.Installation(str(uuid4()), "a" * 64)
        other = self.esp.parent / "usb" if external else self.esp
        support = other / "anathema"
        support.mkdir(parents=True)
        args = support / "xargs.txt"
        args.write_text(f"rd=uuid boot-uuid={old.volume}")
        if not external:
            (support / "xkernel").write_bytes(b"prior kernel")
            (support / "xkc.bin").write_bytes(b"prior collection")
            (self.esp / staged.LOADER).parent.mkdir()
            (self.esp / staged.LOADER).write_bytes(XBOOT)
        proof = previous.evidence(self.esp, old, args if external else None)
        self.selected = replace(self.selected, prior=proof)
        self.discover.return_value = self.selected
        self.prompt.return_value = f"REINSTALL {self.selected.target} {self.selected.guid} {old.volume}"
        self.inspect = self.enterContext(patch.object(previous, "installed", return_value=old))
        self.dst.write(b"old data")
        return args

    def test_reinstall_requires_distinct_confirmation_and_stays_plan_only(self):
        self.prepare_reinstall()
        argv = ["partition.py", "--target", self.selected.target, "--esp", str(self.esp), "--reinstall"]
        with patch.object(os, "geteuid", return_value=0), patch.object(os, "umask"), patch.object(sys, "argv", argv):
            p.main()
        self.prompt.assert_not_called()
        self.prompt.return_value = self.phrase
        with self.assertRaisesRegex(RuntimeError, "Cancelled"):
            self.run_install()
        self.opened.assert_not_called()

    def test_locked_target_and_boot_files_rechecked_before_reinstall(self):
        self.prepare_reinstall()
        old = self.selected.prior.installation
        self.inspect.return_value = replace(old, fingerprint="b" * 64)
        with self.assertRaisesRegex(RuntimeError, "APFS installation changed"):
            self.run_install()
        self.inspect.assert_called_once_with(self.dst, self.selected.size)
        self.inspect.return_value = old
        (self.esp / "anathema/xkernel").write_bytes(b"changed")
        with self.assertRaisesRegex(RuntimeError, "boot files changed"):
            self.run_install()
        self.dst.seek(0)
        self.assertEqual(self.dst.read(8), b"old data")
        self.flush.assert_not_called()
        self.assert_preserved()

    def test_reinstall_refuses_partial_foreign_or_ambiguous_esp(self):
        args = self.prepare_reinstall()
        old = self.selected.prior.installation
        extra = self.esp / "anathema/other"
        extra.write_bytes(b"unrelated")
        with self.assertRaisesRegex(RuntimeError, "Unexpected file"):
            previous.evidence(self.esp, old, None)
        extra.unlink()
        firmware = self.esp / "anathema/firmware-acpi"
        firmware.mkdir()
        (firmware / "other.txt").write_bytes(b"keep")
        with self.assertRaisesRegex(RuntimeError, "firmware directory"):
            previous.evidence(self.esp, old, None)
        (firmware / "other.txt").unlink()
        (self.esp / staged.LOADER).write_bytes(b"MZ unrelated")
        with self.assertRaisesRegex(RuntimeError, "Unrecognized previous"):
            previous.evidence(self.esp, old, None)
        (self.esp / staged.LOADER).unlink()
        with self.assertRaisesRegex(RuntimeError, "loader directory"):
            previous.evidence(self.esp, old, None)
        external = previous.evidence(self.esp, old, args)
        with self.assertRaisesRegex(RuntimeError, "Existing"):
            p.check_esp(self.esp, {}, replace(self.selected, prior=external))

    def test_reinstall_keeps_external_boot_files(self):
        args = self.prepare_reinstall(external=True)
        original = args.read_bytes()
        self.run_install()
        self.assertEqual(args.read_bytes(), original)
        self.assertFalse(list(self.esp.glob("anathema-previous-*")))
        self.assertEqual((self.esp / staged.LOADER).read_text(), staged.LOADER)
        self.assert_preserved()

    def test_reinstall_rolls_back_even_the_move_whose_flush_failed(self):
        args = self.prepare_reinstall()
        original = args.read_bytes()
        libc = p.ctypes.CDLL(None, use_errno=True)
        with patch.object(p.ctypes, "CDLL", return_value=libc), \
                patch.object(libc, "syncfs", side_effect=[0, 0, -1, 0, 0]), \
                self.assertRaisesRegex(OSError, "sync the ESP"):
            self.run_install()
        self.assertEqual(args.read_bytes(), original)
        self.assertEqual((self.esp / staged.LOADER).read_bytes(), XBOOT)

    def test_reinstall_restores_existing_boot_files_if_publish_fails(self):
        args = self.prepare_reinstall()
        original = args.read_bytes()
        move = p.move_directory

        def fail_loader(src, fd, name):
            if name == "EFI/Anathema" and src.parent.parent.name.startswith("ana-"):
                raise OSError("failed to publish loader")
            move(src, fd, name)

        with patch.object(p, "move_directory", side_effect=fail_loader), self.assertRaisesRegex(OSError, "publish loader"):
            self.run_install()
        self.assertEqual(args.read_bytes(), original)
        self.assertEqual((self.esp / "anathema/xkernel").read_bytes(), b"prior kernel")
        self.assertEqual((self.esp / staged.LOADER).read_bytes(), XBOOT)
        self.assertEqual(self.assert_unfinished().prior, self.selected.prior.installation.volume)

    def test_reinstall_keeps_previous_efi_if_temporary_copy_changes(self):
        args = self.prepare_reinstall()
        original = args.read_bytes()

        def alter_copy(*_):
            tmp, = self.esp.glob("ana-*")
            (tmp / "anathema/xkernel").write_bytes(b"changed")

        self.flush.side_effect = alter_copy
        with self.assertRaisesRegex(RuntimeError, "Temporary boot files changed"):
            self.run_install()
        self.assertEqual(args.read_bytes(), original)
        self.assertFalse(list(self.esp.glob("anathema-previous-*")))
        self.assert_unfinished()

    def test_unexpected_boot_override_is_never_published(self):
        def add_override(*_):
            tmp, = self.esp.glob("ana-*")
            (tmp / "anathema/xargs-try.txt").write_text("override")

        self.flush.side_effect = add_override
        with self.assertRaisesRegex(RuntimeError, "Unexpected file"):
            self.run_install()
        self.assertFalse((self.esp / staged.LOADER).exists())
        self.assert_unfinished()

    def test_unsupported_efi_publish_fails_before_writing(self):
        with patch.object(p, "move_directory", side_effect=OSError("no atomic rename")):
            with self.assertRaisesRegex(OSError, "no atomic rename"):
                self.run_install()
        self.assert_untouched()

    def test_changed_generation_during_efi_copy(self):
        self.discover.side_effect = [self.selected, replace(self.selected, generation=3)]
        with self.assertRaisesRegex(RuntimeError, "changed before writing"):
            self.run_install()
        self.assert_untouched()

    def test_data_at_last_byte_refuses_before_copy(self):
        self.dst.seek(-1, 2)
        self.dst.write(b"!")
        with self.assertRaisesRegex(RuntimeError, "zero-filled"):
            self.run_install()
        self.dst.seek(0)
        self.assertEqual(self.dst.read(), bytes(len(self.data) - 1) + b"!")
        self.assert_preserved()

    def test_changed_image_or_boot_file(self):
        self.src = io.BytesIO(b"changed")
        with self.assertRaisesRegex(RuntimeError, "image changed"):
            self.run_install()
        self.assert_untouched()
        self.src = io.BytesIO(self.data)
        self.files[staged.LOADER].write_text("replaced")
        with self.assertRaisesRegex(RuntimeError, "Boot file verification"):
            self.run_install()
        self.assert_untouched()

    def test_bad_readback_never_publishes_efi(self):
        def corrupt(*args):
            self.dst.seek(11)
            self.dst.write(b"!")
        self.flush.side_effect = corrupt
        with self.assertRaisesRegex(RuntimeError, "readback failed"):
            self.run_install()
        self.assertIn("Writing started", self.printed.call_args.args[0])
        self.assertIs(self.printed.call_args.kwargs["file"], sys.stderr)
        self.assertFalse((self.esp / "anathema").exists())
        self.assertFalse((self.esp / staged.LOADER).exists())
        self.assert_unfinished()

    def cut(self, where):
        """An installation that ends as if the power went at `where`: nothing after it runs, and nothing is undone."""
        class PowerCut(BaseException):
            pass

        with patch.object(p, where[0], side_effect=self.counted(getattr(p, where[0]), where[1], PowerCut)), \
                patch.object(shutil, "rmtree"), self.assertRaises(PowerCut):
            self.run_install()

    @staticmethod
    def counted(real, number, error):
        calls = []

        def call(*args):
            calls.append(args)
            if len(calls) > number:
                raise error
            return real(*args)
        return call

    def retry(self):
        record = unfinished.find(self.esp, self.selected.ident())
        p.check_started(self.dst, record)
        self.selected = replace(self.selected, prior=None, retry=record,
                                boot_state=unfinished.boot_state(self.esp, record))
        self.discover.return_value = self.selected
        self.prompt.return_value = f"RETRY /dev/sda4 {self.selected.guid}"
        self.run_install()
        self.dst.seek(0)
        self.assertEqual(self.dst.read(), self.data)
        for name in self.files:
            self.assertEqual((self.esp / name).read_text(), name)
        self.assert_preserved()

    def test_retry_after_a_cut_anywhere_in_the_write_and_the_publication(self):
        # move_directory: the probe, then fresh: two published; reinstall: two archived, two published.
        for reinstall, places in ((False, 2), (True, 4)):
            for place in range(places + 1):
                with self.subTest(reinstall=reinstall, place=place):
                    self.doCleanups()
                    self.setUp()
                    old = {}
                    if reinstall:
                        self.prepare_reinstall()
                        old = {n: (self.esp / n).read_bytes() for n in ("anathema/xkernel", staged.LOADER)}
                    self.cut(("move_directory", place + 1) if place < places else ("verify_boot_copy", 1))
                    if reinstall:
                        self.selected = replace(self.selected, prior=None)
                    self.assertEqual(len(list(self.esp.glob("ana-*"))), 1)
                    self.retry()
                    saved = [b for b in self.esp.glob("anathema-previous-*") if any(f.is_file() for f in b.rglob("*"))]
                    for name, data in old.items():  # the old boot files are kept exactly once
                        self.assertEqual([(b / name).read_bytes() for b in saved if (b / name).exists()], [data])

    def test_retry_after_half_a_write_and_a_try_to_start_the_old_system(self):
        self.prepare_reinstall()

        def half(src, dst, size, digest):
            dst.seek(0)
            dst.write(self.data[:staged.BLOCK * 3])
            raise OSError("power")

        with patch.object(p, "write_verified", side_effect=half), self.assertRaisesRegex(OSError, "power"):
            self.run_install()
        self.assertIn("--retry", self.printed.call_args.args[0])
        (self.esp / "anathema/boot.log").write_text("tried")
        self.retry()

    def test_retry_only_with_every_proof(self):
        with patch.object(p, "write_verified", side_effect=OSError("power")), self.assertRaises(OSError):
            self.run_install()
        record = self.assert_unfinished()
        # The write did not get to the first block: the partition is not ours to erase.
        with self.assertRaisesRegex(RuntimeError, "does not start with"):
            self.retry()
        self.dst.seek(0)
        self.dst.write(self.data[:staged.BLOCK])
        for change in ({"start": 1}, {"size": 1}, {"guid": str(uuid4())}, {"disk_uuid": str(uuid4())}):
            with self.subTest(change=change):
                self.assertIsNone(unfinished.find(self.esp, replace(self.selected, **change).ident()))
        self.selected = replace(self.selected, retry=record, boot_state=unfinished.boot_state(self.esp, record))
        good = dict(self.receipt)
        for key, value in {"sha256": "0" * 64, "volume_uuid": str(uuid4()), "boot": {}}.items():
            self.receipt = {**good, key: value}
            with self.subTest(key=key), self.assertRaisesRegex(RuntimeError, "not the staged build"):
                self.run_install()
        self.receipt = good
        (self.esp / "anathema").mkdir()
        (self.esp / "anathema/xkernel").write_text("someone else's")
        with self.assertRaisesRegex(RuntimeError, "neither the old"):
            unfinished.boot_state(self.esp, record)
        shutil.rmtree(self.esp / "anathema")
        self.selected = replace(self.selected, retry=None, boot_state=())
        self.retry()

    def test_folders_of_unfinished_installations(self):
        other = replace(unfinished.make(self.selected, self.src, self.receipt), start=1)
        for name, content in (("ana-aaaaaaaa", None), ("ana-" + str(uuid4()), None), ("ana-bbbbbbbb", other),
                              ("ana-cccccccc", None), ("anaconda", None)):
            folder = self.esp / name
            (folder / "anathema").mkdir(parents=True)
            (folder / "anathema/xkernel").write_bytes(b"half")
            if content:
                unfinished.write(folder, content)
        (self.esp / "ana-cccccccc/notes.txt").write_text("not ours")
        self.run_install()
        self.assertEqual(sorted(f.name for f in self.esp.glob("ana*")),
                         ["ana-bbbbbbbb", "ana-cccccccc", "anaconda", "anathema"])

    def test_publish_refuses_even_an_empty_existing_directory(self):
        (self.esp / "anathema").mkdir()
        with tempfile.TemporaryDirectory(dir=self.esp) as name:
            tmp = Path(name)
            p.copy_boot_files(self.files, self.receipt["boot"], tmp)
            fd = os.open(self.esp, os.O_DIRECTORY)
            try:
                with self.assertRaises(FileExistsError):
                    p.publish(tmp, fd)
            finally:
                os.close(fd)
        self.assertFalse(list((self.esp / "anathema").iterdir()))
        self.assertFalse((self.esp / staged.LOADER).exists())


class TableTests(unittest.TestCase):
    """The GPT on the disk itself, sector by sector."""
    SECTORS = 100000

    def setUp(self):
        self.disk = uuid4()
        self.parts = [(p.ESP, uuid4(), 2048, 40000), (p.APFS, uuid4(), 40960, 90111)]
        self.build()

    def build(self, required=None):
        self.image = gpt_image(self.SECTORS, self.disk, self.parts, required)

    def sign(self, sector):
        sign_header(self.image, sector)

    def seen(self):
        return {"id": str(self.disk).upper(), "first": 34, "last": self.SECTORS - 34,
                "parts": [{"num": n + 1, "start": first, "size": last - first + 1, "type": kind, "uuid": str(ident).upper()}
                          for n, (kind, ident, first, last) in enumerate(self.parts)]}

    def check(self):
        return gptcheck.check(io.BytesIO(self.image), self.SECTORS, self.seen())

    def test_good_tables(self):
        proof = self.check()
        struct.pack_into("<I", self.image, 458, 0xffffffff)     # as some tools write it
        self.image[446] = 0x80
        self.assertNotEqual(proof, self.check())

    def test_platform_required_target_or_esp(self):
        writing = [str(part[1]) for part in self.parts]
        for part in self.parts:
            self.build(required=part[1])
            with self.assertRaisesRegex(RuntimeError, "platform requires"):
                gptcheck.check(io.BytesIO(self.image), self.SECTORS, self.seen(), writing)

    def test_damage_in_either_copy(self):
        last = self.SECTORS - 1
        for at in (510, 450, 454, 458, 512, 512 + 60, 512 + 100, 1024 + 32, 1024 + 5000,
                   last * 512, last * 512 + 60, last * 512 + 88, (last - 32) * 512 + 32, (last - 32) * 512 + 5000):
            self.build()
            self.image[at] ^= 0x41
            with self.subTest(at=at), self.assertRaises(RuntimeError):
                self.check()

    def test_hybrid_mbr(self):
        self.image[462:478] = struct.pack("<4s4sII", bytes(4), b"\x07\xff\xff\xff", 40960, 49152)
        with self.assertRaisesRegex(RuntimeError, "hybrid"):
            self.check()
        self.build()
        self.image[450] = 0x07
        with self.assertRaisesRegex(RuntimeError, "hybrid"):
            self.check()

    def test_copies_that_are_each_right_but_disagree(self):
        first = bytearray(self.image)
        for change in ("move", "disk"):
            self.image[:] = first
            if change == "move":
                parts = self.parts
                self.parts = [parts[0], (*parts[1][:2], 49152, 90111)]
            else:
                self.disk = uuid4()
            self.build()
            new = bytearray(self.image)
            self.image = new[:self.SECTORS * 256] + first[self.SECTORS * 256:]      # new first copy, old second
            with self.subTest(change=change), self.assertRaisesRegex(RuntimeError, "disagree"):
                self.check()
            self.setUp()
            first = bytearray(self.image)

    def test_header_that_points_elsewhere(self):
        for at, value in ((32, 77), (72, 40), (24, 9)):
            self.build()
            struct.pack_into("<Q", self.image, 512 + at, value)
            self.sign(1)
            with self.subTest(at=at), self.assertRaises(RuntimeError):
                self.check()

    @unittest.skipUnless(shutil.which("sgdisk") and shutil.which("sfdisk"), "needs sgdisk and sfdisk")
    def test_tables_made_by_real_tools(self):
        with tempfile.TemporaryDirectory() as name:
            image = Path(name) / "disk.img"
            sectors = 64 << 11

            def make(*extra):
                with image.open("wb") as f:
                    f.truncate(sectors * 512)
                online.output("sgdisk", "-n", "1:2048:+20M", "-t", "1:ef00", "-n", "2:0:0", "-t", "2:af0a", *extra, image)

            def check():
                # sfdisk answers for every one of these tables, with a warning at most.
                seen = online.gpt(str(image))
                with image.open("rb") as raw:
                    gptcheck.check(raw, sectors, seen)

            make()
            check()
            make("--hybrid", "2")
            with self.assertRaisesRegex(RuntimeError, "hybrid"):
                check()
            for at in (512 + 40, 1024 + 40, (sectors - 1) * 512 + 40, (sectors - 33) * 512 + 40):
                make()
                with image.open("r+b") as f:
                    f.seek(at)
                    f.write(b"\x99")
                with self.subTest(at=at), self.assertRaisesRegex(RuntimeError, "damaged"):
                    check()

    def test_disk_that_grew_and_table_the_system_sees_otherwise(self):
        self.image += bytes(512 * 100)
        with self.assertRaises(RuntimeError):
            gptcheck.check(io.BytesIO(self.image), self.SECTORS + 100, self.seen())
        self.build()
        seen = self.seen()
        seen["parts"][1]["start"] += 8
        with self.assertRaisesRegex(RuntimeError, "not the one the system"):
            gptcheck.check(io.BytesIO(self.image), self.SECTORS, seen)
        self.parts[1] = (*self.parts[1][:2], 30000, 90111)
        self.build()
        with self.assertRaisesRegex(RuntimeError, "Overlapping"):
            self.check()


@unittest.skipUnless(os.environ.get("ANATHEMA_TEST_FIXTURE"), "needs a generated APFS fixture")
class StageTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(os.environ["ANATHEMA_TEST_FIXTURE"])
        self.uuid = UUID((self.root / "volume-uuid").read_text().strip())

    def test_system_and_preboot(self):
        with (self.root / "apfs.img").open("rb") as src:
            receipt, files = staged.verify(self.root, src, SIZE)
            self.assertEqual(src.tell(), 0)
            self.assertEqual(receipt["volume_uuid"], str(self.uuid))
            self.assertEqual(files[staged.LOADER].read_bytes()[:2], b"MZ")
            self.assertIn("anathema/xcpu.txt", files)
            with self.assertRaisesRegex(RuntimeError, "boot UUID"):
                staged.check_apfs(src, SIZE, uuid4())
            with self.assertRaisesRegex(RuntimeError, "fit partition"):
                staged.check_apfs(src, 641 << 20, self.uuid)
        with (self.root / "single.img").open("rb") as src:
            with self.assertRaisesRegex(RuntimeError, "Preboot"):
                staged.check_apfs(src, 128 << 20, self.uuid)

    def test_previous_layouts_and_boot_evidence(self):
        for name in ("apfs.img", "single.img", "used.img"):
            path = self.root / name
            with path.open("rb") as src:
                old = previous.installed(src, path.stat().st_size)
                self.assertEqual(old.volume, str(self.uuid))
                self.assertEqual(src.tell(), 0)
                previous.boot_arguments(self.root / "esp/anathema/xargs.txt", old)
                with self.assertRaisesRegex(RuntimeError, "length"):
                    previous.installed(src, path.stat().st_size - staged.BLOCK)
        with tempfile.TemporaryDirectory() as tmp:
            args = Path(tmp) / "xargs.txt"
            for bad in (f"rd=uuid boot-uuid={uuid4()}", f"boot-uuid={self.uuid}",
                        f"rd=uuid boot-uuid={self.uuid} boot-uuid={self.uuid}",
                        f"rd=uuid rd=disk0s1 boot-uuid={self.uuid}"):
                args.write_text(bad)
                with self.assertRaisesRegex(RuntimeError, "Previous boot UUID"):
                    previous.boot_arguments(args, old)

    def test_refuse_foreign_or_changed_checkpoint(self):
        # Keep the original fixture untouched, including when the tests run concurrently.
        with (self.root / "apfs.img").open("rb") as src, tempfile.TemporaryFile() as copy:
            def put(number, data):
                data[:8] = staged.checksum(data)
                copy.seek(number * staged.BLOCK)
                copy.write(data)

            def get(number):
                return bytearray(staged.block(src, number, SIZE))

            nx = get(0)
            omap_at, = struct.unpack_from("<Q", nx, 160)
            omap = get(omap_at)
            tree_at, = struct.unpack_from("<Q", omap, 48)
            tree = get(tree_at)
            volume, = struct.unpack_from("<Q", tree, staged.BLOCK - 48)
            preboot, = struct.unpack_from("<Q", tree, staged.BLOCK - 64)
            copy.truncate(SIZE)
            for number in (0, omap_at, tree_at, volume, preboot):
                put(number, get(number))
            with self.assertRaisesRegex(RuntimeError, "Missing or misplaced APFS checkpoint"):
                previous.installed(copy, SIZE)
            put(2, get(2))
            with self.assertRaisesRegex(RuntimeError, "checkpoint map"):
                previous.installed(copy, SIZE)
            put(1, get(1))
            old = previous.installed(copy, SIZE)
            extra = get(0)
            struct.pack_into("<Q", extra, 200, 12345)
            for number in (0, 2):
                put(number, extra)
            with self.assertRaisesRegex(RuntimeError, "only system and Preboot"):
                staged.check_apfs(copy, SIZE, self.uuid)
            for number in (0, 2):
                put(number, get(number))
            for number, offset, value in [(volume, 272, b"other"), (volume, 704, b"OSX"),
                                          (volume, 264, b"\0"), (preboot, 964, b"\0"),
                                          (tree_at, 58, b"\xff\xff"), (omap_at, 48, bytes([255]) * 8)]:
                data = get(number)
                data[offset:offset + len(value)] = value
                put(number, data)
                with self.subTest(offset=offset), self.assertRaises(RuntimeError):
                    previous.installed(copy, SIZE)
                put(number, get(number))
            # A newer checkpoint has its own map. A stale map cannot prove the new layout.
            struct.pack_into("<Q", nx, 16, 2)
            struct.pack_into("<II", nx, 136, 2, 2)
            put(3, get(1))
            put(4, nx)
            with self.assertRaisesRegex(RuntimeError, "checkpoint map"):
                previous.installed(copy, SIZE)
            mapping = get(1)
            struct.pack_into("<Q", mapping, 16, 2)
            put(3, mapping)
            self.assertNotEqual(previous.installed(copy, SIZE), old)
            with self.assertRaisesRegex(RuntimeError, "checkpoint has advanced"):
                staged.check_apfs(copy, SIZE, self.uuid)
            # Block zero still looks valid, but a newer checkpoint has a third volume.
            struct.pack_into("<Q", nx, 200, 12345)
            put(4, nx)
            with self.assertRaisesRegex(RuntimeError, "volume set"):
                previous.installed(copy, SIZE)
            copy.seek(4 * staged.BLOCK)
            copy.write(bytes(8))
            with self.assertRaisesRegex(RuntimeError, "checksum"):
                previous.installed(copy, SIZE)
            # The descriptor ring can end with the map and wrap to the first slot for NXSB.
            count, = struct.unpack_from("<I", nx, 104)
            wrapped = get(0)
            struct.pack_into("<Q", wrapped, 16, 3)
            struct.pack_into("<II", wrapped, 136, count - 1, 2)
            struct.pack_into("<Q", mapping, 16, 3)
            put(count, mapping)
            put(1, wrapped)
            for number in (3, 4):
                copy.seek(number * staged.BLOCK)
                copy.write(bytes(staged.BLOCK))
            self.assertEqual(previous.installed(copy, SIZE).volume, str(self.uuid))

    def test_volume_that_macos_has_unmounted(self):
        # Block zero is written last, with the newest transaction and other counters than the ring's copy.
        with tempfile.TemporaryFile() as copy, (self.root / "apfs.img").open("rb") as src:
            shutil.copyfileobj(src, copy, p.CHUNK)
            before = previous.installed(copy, SIZE)
            clean = staged.block(copy, 0, SIZE)

            def zero(offset, value):
                data = bytearray(clean)
                data[offset:offset + len(value)] = value
                data[:8] = staged.checksum(data)
                copy.seek(0)
                copy.write(data)

            for offset in (984, 1232):
                zero(offset, b"\x07\x01")
                self.assertEqual(previous.installed(copy, SIZE), before)
                with self.assertRaisesRegex(RuntimeError, "has advanced"):  # a staged image is never of this kind
                    staged.check_apfs(copy, SIZE, self.uuid)
            for offset in (48, 88, 152, 160, 176, 976, 1240, 1300, 4088):
                zero(offset, bytes([clean[offset] ^ 1]))
                with self.subTest(offset=offset), self.assertRaisesRegex(RuntimeError, "Conflicting"):
                    previous.installed(copy, SIZE)

    def test_only_the_volumes_macos_adds_by_itself(self):
        with (self.root / "used.img").open("rb") as src, tempfile.TemporaryFile() as copy:
            shutil.copyfileobj(src, copy)
            previous.installed(copy, SIZE)
            with self.assertRaisesRegex(RuntimeError, "advanced|only system and Preboot"):
                staged.check_apfs(copy, SIZE, self.uuid)
            for index, other in ((2, 3), (3, 2)):
                at = SIZE // staged.BLOCK - 8 + index
                good = staged.block(copy, at, SIZE)
                twin = staged.block(copy, SIZE // staged.BLOCK - 8 + other, SIZE)
                for offset, value in ((704, b"Data\0"), (964, b"\x40\0"), (272, b"newfs_apfs (1)\0"), (264, b"\0"), (36, b"\0"),
                                      (240, twin[240:256])):
                    data = bytearray(good)
                    data[offset:offset + len(value)] = value
                    data[:8] = staged.checksum(data)
                    copy.seek(at * staged.BLOCK)
                    copy.write(data)
                    with self.subTest(index=index, offset=offset), self.assertRaises(RuntimeError):
                        previous.installed(copy, SIZE)
                # twice the same kind
                data = bytearray(good)
                data[272:304], data[704:960], data[964:966] = twin[272:304], twin[704:960], twin[964:966]
                data[:8] = staged.checksum(data)
                copy.seek(at * staged.BLOCK)
                copy.write(data)
                with self.assertRaisesRegex(RuntimeError, "Expected an unencrypted"):
                    previous.installed(copy, SIZE)
                copy.seek(at * staged.BLOCK)
                copy.write(good)
            previous.installed(copy, SIZE)

    def test_checksums_and_bounds(self):
        with (self.root / "apfs.img").open("rb") as src:
            data = bytearray(src.read(staged.BLOCK))
        data[512] ^= 1
        with self.assertRaisesRegex(RuntimeError, "checksum"):
            staged.block(io.BytesIO(data), 0, len(data))
        with self.assertRaisesRegex(RuntimeError, "outside"):
            staged.block(io.BytesIO(data), 1, len(data))

    def test_boot_uuid_and_optional_cpu_list(self):
        with tempfile.TemporaryDirectory() as name:
            out = Path(name)
            shutil.copytree(self.root / "esp", out / "esp")
            (out / "esp/anathema/xcpu.txt").unlink()
            files = staged.boot_files(out, self.uuid)
            self.assertNotIn("anathema/xcpu.txt", files)
            args = files["anathema/xargs.txt"]
            for text in (f"boot-uuid={self.uuid}", f"rd=uuid boot-uuid={uuid4()}",
                         f"rd=uuid boot-uuid={self.uuid} rd=disk0s1",
                         f"rd=uuid boot-uuid={self.uuid} boot-uuid={self.uuid}"):
                args.write_text(text)
                with self.assertRaisesRegex(RuntimeError, "EFI boot UUID"):
                    staged.boot_files(out, self.uuid)


if __name__ == "__main__":
    unittest.main()
