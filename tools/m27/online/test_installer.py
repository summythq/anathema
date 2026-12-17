"""No root, real disks, network, or Apple installer required."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import installer as i
from windows import stage


EMPTY = {"name": "nvme0n1", "serial": "test-123456", "type": "disk", "tran": "nvme",
         "size": i.MIN_DISK, "log-sec": 512, "rm": False, "ro": False, "hotplug": False,
         "mountpoints": [None], "pttype": None, "fstype": None}


class GuardTests(unittest.TestCase):
    def test_rootapply_diagnostics_between_events(self):
        with patch.object(i.sp, "Popen") as popen, patch("builtins.print") as printed:
            proc = popen.return_value.__enter__.return_value
            proc.stdout = [
                '{"event":"step","id":"root","title":"Assembling"}\n',
                'opened up 123 paths on the host\n',
                '== inst.sh: stock dyld caches\n',
                'fix37: private account info\n',
                'rootapply done: 32 manifest entries -> apply.jsonl\n',
                '{"event":"step","id":"apfs","title":"Writing volume"}\n',
                '{"event":"built"}\n',
            ]
            proc.wait.return_value = 0
            i.engine("build")
            printed.assert_any_call("\nWriting volume")
            self.assertNotIn("private account info", str(printed.call_args_list))

    def test_build_protocol_failures(self):
        root = '{"event":"step","id":"root","title":"Assembling"}'
        apfs = '{"event":"step","id":"apfs","title":"Writing"}'
        for lines, code, error in [
            ([root, '== inst.sh'], 0, "without confirming"),
            ([root, '{"event":'], 0, "Invalid engine event"),
            ([root, apfs, 'unexpected'], 0, "Invalid engine event"),
            ([root, 'apply done', '{"event":"built"}'], 1, "exit 1"),
        ]:
            with self.subTest(lines=lines), patch.object(i.sp, "Popen") as popen, patch("builtins.print"):
                proc = popen.return_value.__enter__.return_value
                proc.stdout = lines
                proc.wait.return_value = code
                with self.assertRaisesRegex(RuntimeError, error):
                    i.engine("build")

    def test_staging_header_matches_runtime_on_windows(self):
        source = Path(__file__).resolve().parents[1] / "aot/rt/aot.h"
        data = source.read_bytes().replace(b"\r\n", b"\n")
        with tempfile.TemporaryDirectory() as name:
            tmp = Path(name)
            header = tmp / "aot.h"
            header.write_bytes(data + b"changed")
            with self.assertRaisesRegex(RuntimeError, "8b13168"):
                stage.prepare_header(tmp, header)
            header.write_bytes(data.replace(b"\n", b"\r\n"))
            include = stage.prepare_header(tmp, header)
            self.assertEqual((include / "aot.h").read_bytes(), data)

    def test_build_job_budget(self):
        for options, expected in [({}, "2"), ({"jobs": 6}, "6")]:
            with self.subTest(options=options), patch.object(i, "engine", return_value="terms") as engine:
                i.build(Path("cache"), Path("out"), i.ROOT, "terms", "test", **options)
                args = engine.call_args.args
                self.assertEqual(args[0], "build")
                self.assertEqual(args[args.index("--jobs") + 1], expected)
                self.assertIn("--password-stdin", args)

    def test_only_unused_internal_disks(self):
        self.assertTrue(i.eligible(EMPTY))
        self.assertTrue(i.eligible(dict(EMPTY, name="sda", tran="sata")))
        for field, value in [
            ("tran", "usb"), ("tran", None), ("rm", True), ("ro", True), ("hotplug", True),
            ("pttype", "gpt"), ("fstype", "ext4"), ("children", [{"name": "nvme0n1p1"}]),
            ("mountpoints", ["/"]), ("log-sec", 4096), ("serial", None), ("serial", " "),
            ("name", "loop0"), ("type", "part"), ("size", i.MIN_DISK - 1)
        ]:
            with self.subTest(field=field):
                self.assertFalse(i.eligible({**EMPTY, field: value}))

    def test_disk_changed_before_format(self):
        with patch.object(i, "disks", return_value=[dict(EMPTY, serial="changed")]), \
             patch.object(i, "run") as command:
            with self.assertRaisesRegex(RuntimeError, "Drive changed"):
                i.prepare(EMPTY, "13")
            command.assert_not_called()

    def test_replugged_disk(self):
        with patch.object(i, "generation", return_value="14"):
            with self.assertRaisesRegex(RuntimeError, "replaced"):
                i.confirm_drive(EMPTY, "13")

    def test_signature(self):
        with patch.object(i, "output", return_value="gpt"):
            with self.assertRaisesRegex(RuntimeError, "signatures"):
                i.blank(EMPTY)

    def test_partition_names(self):
        self.assertEqual(i.partition("/dev/nvme0n1", 3), "/dev/nvme0n1p3")
        self.assertEqual(i.partition("/dev/sda", 1), "/dev/sda1")

    def test_efi_must_point_to_root(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(i, "copy_verified") as write:
            out = Path(tmp)
            (out / "esp/anathema").mkdir(parents=True)
            (out / "volume-uuid").write_text("fedcba98-1234-1234-1234-123456789abc")
            (out / "esp/anathema/xargs.txt").write_text("boot-uuid=0000")
            with self.assertRaisesRegex(RuntimeError, "UUID"):
                i.populate("efi", "apfs", out, EMPTY, "13")
            write.assert_not_called()

    def test_wrong_size_and_readback(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(i, "output", return_value="4"):
            src, dst = Path(tmp) / "src", Path(tmp) / "dst"
            src.write_bytes(b"test")
            dst.write_bytes(b"disk")
            with self.assertRaisesRegex(RuntimeError, "image size"):
                i.copy_verified(src, dst, 3)
            self.assertEqual(dst.read_bytes(), b"disk")
            with patch.object(i, "run"):
                i.copy_verified(src, dst, 4)
            self.assertEqual(dst.read_bytes(), b"test")
            with patch.object(i, "run", side_effect=lambda *args: dst.write_bytes(b"oops")):
                with self.assertRaisesRegex(RuntimeError, "Read-back"):
                    i.copy_verified(src, dst, 4)


if __name__ == "__main__":
    unittest.main()
