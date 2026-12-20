"""Partition-only tests. Set ANATHEMA_TEST_FIXTURE to partition_fixture.py's output."""
import io
import os
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch
from uuid import UUID, uuid4

import installer as online
import partition as p
import staged


class PlanTests(unittest.TestCase):
    def setUp(self):
        self.target = "/dev/nvme0n1p3"
        self.mount = {"id": 12, "target": "/boot/efi", "maj:min": "259:1", "fstype": "vfat",
                      "fsroot": "/", "options": "rw,nosuid,nodev"}
        self.disk = {"type": "disk", "tran": "nvme", "size": 80 << 30, "serial": "test-123",
                     "name": "nvme0n1", "pttype": "gpt", "ptuuid": str(uuid4()), "fstype": None,
                     "log-sec": 512, "rm": False, "ro": False, "hotplug": False, "children": []}
        self.table = {"first": 34, "last": self.disk["size"] // 512 - 34, "parts": []}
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
        self.assertEqual(selected.size, online.ROOT_MIN)
        self.assertEqual(selected.guid, self.table["parts"][2]["uuid"])
        self.assertEqual(selected.esp_guid, self.table["parts"][0]["uuid"])
        self.assertEqual(selected.start, 4353 * 2048)
        for self.target in ("/dev/nvme0n1p1", "/dev/nvme0n1p2", "/dev/nvme0n1p4"):
            with self.assertRaises(RuntimeError):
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
            (self.table["parts"][2], {"start": 2048, "type": p.ESP, "name": "recovery",
                                       "size": 123, "uuid": self.table["parts"][1]["uuid"]}),
        ]:
            for key, value in changed.items():
                with self.subTest(field=key, value=value), patch.dict(obj, {key: value}), self.assertRaises(RuntimeError):
                    self.select()

    def test_partition_size_and_alignment(self):
        for size in (online.ROOT_MIN - p.MIB, online.ROOT_MAX + p.MIB, online.ROOT_MIN + 4096):
            self.disk["children"][2]["size"] = size
            self.table["parts"][2]["size"] = size // 512
            with self.assertRaises(RuntimeError):
                self.select()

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


@unittest.skipUnless(os.environ.get("ANATHEMA_TEST_FIXTURE"), "needs a generated APFS fixture")
class StageTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(os.environ["ANATHEMA_TEST_FIXTURE"])
        self.uuid = UUID((self.root / "volume-uuid").read_text().strip())

    def test_system_and_preboot(self):
        with (self.root / "apfs.img").open("rb") as src:
            receipt, files = staged.verify(self.root, src, 640 << 20)
            self.assertEqual(src.tell(), 0)
            self.assertEqual(receipt["volume_uuid"], str(self.uuid))
            self.assertEqual(files[staged.LOADER].read_bytes(), b"fixture loader")
            self.assertIn("anathema/xcpu.txt", files)
            with self.assertRaisesRegex(RuntimeError, "boot UUID"):
                staged.check_apfs(src, 640 << 20, uuid4())
            with self.assertRaisesRegex(RuntimeError, "fit partition"):
                staged.check_apfs(src, 641 << 20, self.uuid)
        with (self.root / "single.img").open("rb") as src:
            with self.assertRaisesRegex(RuntimeError, "Preboot"):
                staged.check_apfs(src, 128 << 20, self.uuid)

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
                         f"rd=uuid boot-uuid={self.uuid} boot-uuid={self.uuid}"):
                args.write_text(text)
                with self.assertRaisesRegex(RuntimeError, "EFI boot UUID"):
                    staged.boot_files(out, self.uuid)


if __name__ == "__main__":
    unittest.main()
