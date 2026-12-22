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

import installer as online
import partition as p
import previous
import staged
from partition_fixture import SIZE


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
        self.receipt = {"sha256": hashlib.sha256(self.data).hexdigest(),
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
            (self.esp / staged.LOADER).write_bytes(b"MZ...anathema-xboot")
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
            p.check_esp(self.esp, {}, external)

    def test_reinstall_keeps_external_boot_files(self):
        args = self.prepare_reinstall(external=True)
        original = args.read_bytes()
        self.run_install()
        self.assertEqual(args.read_bytes(), original)
        self.assertFalse(list(self.esp.glob("anathema-previous-*")))
        self.assertEqual((self.esp / staged.LOADER).read_text(), staged.LOADER)
        self.assert_preserved()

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
        self.assertEqual((self.esp / staged.LOADER).read_bytes(), b"MZ...anathema-xboot")
        self.assert_preserved()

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
        self.assert_preserved()

    def test_unexpected_boot_override_is_never_published(self):
        def add_override(*_):
            tmp, = self.esp.glob("ana-*")
            (tmp / "anathema/xargs-try.txt").write_text("override")

        self.flush.side_effect = add_override
        with self.assertRaisesRegex(RuntimeError, "Unexpected file"):
            self.run_install()
        self.assertFalse((self.esp / staged.LOADER).exists())
        self.assert_preserved()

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
        self.assert_preserved()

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
        for name in ("apfs.img", "single.img"):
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
