"""Partition-only tests. Set ANATHEMA_TEST_FIXTURE to partition_fixture.py's output."""
import io
import os
from pathlib import Path
import shutil
import tempfile
import unittest
from uuid import UUID, uuid4

import staged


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
