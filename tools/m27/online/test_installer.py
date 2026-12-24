"""No root, real disks, network, or Apple installer required."""
import hashlib
import json
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import installer as i
import stage


EMPTY = {"name": "nvme0n1", "serial": "test-123456", "type": "disk", "tran": "nvme",
         "size": i.MIN_DISK, "log-sec": 512, "rm": False, "ro": False, "hotplug": False,
         "mountpoints": [None], "pttype": None, "fstype": None}


class GuardTests(unittest.TestCase):
    def test_exact_stage_size_or_preview(self):
        base = ["stage.py", "bundle", "a" * 64]
        for flags, expected in [([], None), (["--size-bytes", "75000000512"], 75000000512),
                                (["--size-mib", "40960"], i.ROOT_MIN), (["--size-bytes", str(i.ROOT_MAX)], i.ROOT_MAX)]:
            with self.subTest(flags=flags), patch.object(sys, "argv", base + flags):
                self.assertEqual(stage.arguments().size_bytes, expected)
        for flags in [["--size-mib", "71525.5"], ["--size-bytes", "75000000000"],
                      ["--size-bytes", str(i.ROOT_MAX + 4096)], ["--size-bytes", str(i.ROOT_MIN - 4096)],
                      ["--size-bytes", "75000000512", "--size-mib", "71525"]]:
            with self.subTest(flags=flags), patch.object(sys, "argv", base + flags), \
                    patch.object(sys, "stderr"), self.assertRaises(SystemExit):
                stage.arguments()

    @unittest.skipUnless(sys.platform == "linux", "the staging command runs in Linux")
    def test_linux_preview_has_no_windows_or_build_dependency(self):
        with tempfile.TemporaryDirectory() as name, patch.object(stage, "extract"), \
                patch.object(stage.os, "umask"), patch.object(i, "output", return_value="ext2/ext3") as output, \
                patch.object(i, "engine", return_value="terms") as engine, patch.object(i, "review") as review, \
                patch.object(i, "build") as build, patch("builtins.print"), \
                patch.object(sys, "argv", ["stage.py", "bundle", "a"*64, "--work-dir", name]):
            if Path(name).stat().st_uid == 0:
                self.skipTest("staging as root is forbidden")
            stage.main()
            engine.assert_called_once()
            self.assertTrue(engine.call_args.kwargs["preview"])
            review.assert_not_called()
            build.assert_not_called()
            self.assertEqual([call.args[0] for call in output.call_args_list], ["stat"])

    def test_stage_checks_digest_before_opening_bundle(self):
        with tempfile.TemporaryDirectory() as name, patch.object(stage, "check_engine") as check:
            root = Path(name)
            source = root / "bundle.tar.gz"
            core = root / "core"
            core.write_bytes(b"test")
            with tarfile.open(source, "w:gz") as archive:
                archive.add(core, "beta/anathema-core")
            bad = root / "bad"
            bad.mkdir()
            with self.assertRaisesRegex(RuntimeError, "hash"):
                stage.extract(source, "0" * 64, bad)
            self.assertFalse((bad / "root").exists())
            check.assert_not_called()
            with patch.object(i, "CORE"), patch.object(i, "ASSETS"):
                stage.extract(source, hashlib.sha256(source.read_bytes()).hexdigest().upper(), root)
                self.assertEqual(i.CORE.read_bytes(), b"test")
                self.assertEqual(i.ASSETS, root / "root/beta/assets")
                check.assert_called_once()

    def test_stage_retry_rebuilds_installable_files(self):
        with tempfile.TemporaryDirectory() as name:
            out = Path(name) / "out"
            stage.prepare_output(out)
            stamps = out / ".done"
            stamps.mkdir(parents=True)
            for step in ("extract", "aot", "root", "apfs", "kernel", "esp"):
                (stamps / step).write_text("unchanged inputs")
            receipt = out / "partition.json"
            receipt.write_text("previous receipt")
            stage.prepare_output(out)
            self.assertFalse(receipt.exists())
            self.assertEqual({p.name for p in stamps.iterdir()}, {"extract", "aot", "root"})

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
            self.assertIn("Writing volume", str(printed.call_args_list))
            self.assertNotIn("private account info", str(printed.call_args_list))

    def test_build_protocol_failures(self):
        root = '{"event":"step","id":"root","title":"Assembling"}'
        apfs = '{"event":"step","id":"apfs","title":"Writing"}'
        for lines, code, error in [
            ([root, '== inst.sh'], 0, "without confirming"),
            ([root, '{"event":'], 0, "without confirming"),
            ([root, apfs, 'unexpected'], 0, "without confirming"),
            ([root, 'apply done', '{"event":"built"}'], 1, "exit 1"),
        ]:
            with self.subTest(lines=lines), patch.object(i.sp, "Popen") as popen, patch("builtins.print"):
                proc = popen.return_value.__enter__.return_value
                proc.stdout = lines
                proc.wait.return_value = code
                with self.assertRaisesRegex(RuntimeError, error):
                    i.engine("build")

    def test_stage_refuses_old_engine_or_missing_backend(self):
        with patch.object(i, "check_assets"), patch.object(i, "CORE") as core, patch.object(i, "output") as backends:
            core.read_bytes.return_value = b"license-sha256 26C5056a"
            with self.assertRaisesRegex(RuntimeError, "26C62"):
                stage.check_engine()
            backends.assert_not_called()
            core.read_bytes.return_value = b"license-sha256 --installed --aot-glue 26C62"
            with tempfile.TemporaryDirectory() as tmp, patch.object(i, "ASSETS", Path(tmp)):
                helper = i.ASSETS / "Anathema.app/Contents/MacOS/anathema-update-helper"
                helper.parent.mkdir(parents=True)
                helper.write_bytes(b"old helper")
                loader = i.ASSETS / "BOOTX64.EFI"
                loader.write_bytes(stage.staged.TWO_PLACES)
                with self.assertRaisesRegex(RuntimeError, "Unsafe updater"):
                    stage.check_engine()
                helper.write_bytes(b"too old for a shared boot partition")
                loader.write_bytes(b"old loader")
                with self.assertRaisesRegex(RuntimeError, "loader"):
                    stage.check_engine()
                loader.write_bytes(stage.staged.TWO_PLACES)
                self.check_backends(backends)

    def check_backends(self, backends):
        backends.return_value = "c"
        with self.assertRaisesRegex(RuntimeError, "Cranelift"):
            stage.check_engine()
        backends.return_value = "c\ncranelift"
        stage.check_engine()

    def test_stage_stops_if_terms_change(self):
        with patch.object(i, "engine", return_value="different") as engine:
            with self.assertRaisesRegex(RuntimeError, "License changed"):
                i.build(Path("cache"), Path("out"), i.ROOT_DEFAULT, "terms", "test")
            self.assertEqual(engine.call_count, 1)
            self.assertIn("--license-sha256", engine.call_args.args)

    def test_build_job_budget(self):
        for options, expected in [({}, "2"), ({"jobs": 6}, "6")]:
            with self.subTest(options=options), patch.object(i, "engine", return_value="terms") as engine:
                i.build(Path("cache"), Path("out"), i.ROOT_DEFAULT, "terms", "test", **options)
                args = engine.call_args.args
                self.assertEqual(args[0], "build")
                self.assertEqual(args[args.index("--jobs") + 1], expected)
                self.assertIn("--password-stdin", args)
                self.assertNotIn("test", args)
                self.assertIn("--installed", args)
                self.assertNotIn("--target", args)
                self.assertEqual(args[args.index("--aot-glue") + 1], "cranelift")
                self.assertEqual(args[args.index("--size") + 1], str(i.ROOT_DEFAULT))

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
                i.prepare(EMPTY, "13", i.ROOT_DEFAULT)
            command.assert_not_called()

    def test_usb_menu_only_takes_other_usb_drives(self):
        usb = dict(EMPTY, name="sdb", tran="usb", rm=True, hotplug=True)
        self.assertTrue(i.eligible(usb, True, "sda"))
        # The booted installer, an unknown installer, internal drives and used disks are refused.
        self.assertFalse(i.eligible(dict(usb, name="sda"), True, "sda"))
        self.assertFalse(i.eligible(usb, True, None))
        self.assertFalse(i.eligible(EMPTY, True, "sdb"))
        self.assertFalse(i.eligible(dict(EMPTY, name="sda", tran="sata"), True, "sdb"))
        for field, value in [
            ("ro", True), ("pttype", "gpt"), ("fstype", "exfat"), ("children", [{"name": "sdb1"}]),
            ("mountpoints", ["/mnt"]), ("log-sec", 4096), ("serial", None),
            ("size", i.MIN_DISK - 1), ("name", "loop0"), ("type", "part")
        ]:
            with self.subTest(field=field):
                self.assertFalse(i.eligible({**usb, field: value}, True, "sda"))

    def test_ssd_menu_still_refuses_usb(self):
        usb = dict(EMPTY, name="sdb", tran="usb", rm=True, hotplug=True)
        self.assertFalse(i.eligible(usb))
        self.assertFalse(i.eligible(usb, False, "sda"))

    def test_usb_menu_fails_closed_without_the_installer_disk(self):
        with patch.object(i, "output", side_effect=["/dev/sda1", ""]):
            with self.assertRaisesRegex(RuntimeError, "installer USB"):
                i.live_disk()
        with patch.object(i, "output", side_effect=["/dev/sda1", "sda"]):
            self.assertEqual(i.live_disk(), "sda")

    def test_usb_disk_changed_before_format(self):
        usb = dict(EMPTY, name="sdb", tran="usb", rm=True, hotplug=True)
        with patch.object(i, "live_disk", return_value="sda"), \
             patch.object(i, "disks", return_value=[dict(usb, serial="changed")]), \
             patch.object(i, "run") as command:
            with self.assertRaisesRegex(RuntimeError, "Drive changed"):
                i.prepare(usb, "13", i.ROOT_MIN, True)
            command.assert_not_called()

    def test_replugged_disk(self):
        with patch.object(i, "generation", return_value="14"):
            with self.assertRaisesRegex(RuntimeError, "replaced"):
                i.confirm_drive(EMPTY, "13")

    def test_signature(self):
        with patch.object(i, "output", return_value="gpt"):
            with self.assertRaisesRegex(RuntimeError, "signatures"):
                i.blank(EMPTY)

    def test_size_choices(self):
        big = dict(EMPTY, size=256 * i.GIB)
        self.assertEqual(i.root_size(big), i.ROOT_DEFAULT)
        self.assertEqual(i.root_size(big, "min"), i.ROOT_MIN)
        room = (256 * i.GIB - i.ESP - i.SCRATCH - 4 * i.MIB) // i.GIB * i.GIB
        self.assertEqual(i.root_size(big, "max"), room)
        self.assertEqual(i.root_size(big, 100 * i.GIB + 5), 100 * i.GIB)
        small = dict(EMPTY, size=i.MIN_DISK)
        self.assertLess(i.root_size(small), i.ROOT_DEFAULT)
        self.assertGreaterEqual(i.root_size(small), i.ROOT_MIN)
        self.assertEqual(i.root_size(small, "max"), i.root_room(small))
        self.assertTrue(i.eligible(small))
        with self.assertRaisesRegex(RuntimeError, "at least"):
            i.root_size(big, i.ROOT_MIN - i.GIB)
        with self.assertRaisesRegex(RuntimeError, "room for at most"):
            i.root_size(big, room + i.GIB)
        self.assertEqual(i.root_room(dict(EMPTY, size=4 << 40)), i.ROOT_MAX)

    def test_smallest_drive_holds_the_floor(self):
        self.assertGreaterEqual(i.MIN_DISK, i.ESP + i.ROOT_MIN + i.SCRATCH)
        self.assertEqual(i.root_room(EMPTY) >= i.ROOT_MIN, True)
        self.assertTrue(i.eligible(dict(EMPTY, size=i.MIN_DISK)))

    def test_chooser(self):
        big = dict(EMPTY, size=256 * i.GIB)
        for typed, want in [("", i.ROOT_DEFAULT), ("1", i.ROOT_MIN), ("80", 80 * i.GIB), ("80 GiB", 80 * i.GIB)]:
            with patch("builtins.input", return_value=typed):
                self.assertEqual(i.choose_root(big), want, typed)
        with patch("builtins.input", return_value="lots"):
            with self.assertRaises(RuntimeError):
                i.choose_root(big)

    def test_only_the_used_prefix_is_written(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(i, "output", return_value="8"), patch.object(i, "run"):
            src, dst = Path(tmp) / "src", Path(tmp) / "dst"
            src.write_bytes(b"datafree")
            dst.write_bytes(b"XXXXXXXX")
            i.copy_verified(src, dst, 8, 4)
            self.assertEqual(dst.read_bytes(), b"dataXXXX")

    def test_prepare_hands_back_the_three_partitions(self):
        disk = dict(EMPTY, size=256 * i.GIB)
        lengths = iter([i.ESP, i.ROOT_DEFAULT, 100 * i.GIB])
        with patch.object(i, "disks", return_value=[disk]), patch.object(i, "blank", return_value="/dev/nvme0n1"), \
             patch.object(i, "generation", return_value="13"), patch.object(i, "run"), \
             patch.object(i, "output", side_effect=lambda *a: "nvme0n1" if "PKNAME" in a[2] else str(next(lengths))):
            parts = i.prepare(disk, "13", i.ROOT_DEFAULT)
        self.assertEqual(parts, ["/dev/nvme0n1p1", "/dev/nvme0n1p2", "/dev/nvme0n1p3"])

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
                i.populate("efi", out, EMPTY, "13")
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


STICK = {"name": "sdb", "serial": "stick-654321", "type": "disk", "tran": "usb", "ro": False,
         "log-sec": 512, "model": "Stick", "size": 1 << 40,
         "children": [{"name": "sdb1", "mountpoints": [None]},
                      {"name": "sdb2", "mountpoints": ["/run/live/medium"]},
                      {"name": "sdb3", "mountpoints": [None]}]}
SYSFS = {("sdb1", "partition"): 1, ("sdb1", "start"): 2048, ("sdb1", "size"): 32768,
         ("sdb2", "partition"): 2, ("sdb2", "start"): 34816, ("sdb2", "size"): 3145728,
         ("sdb3", "partition"): 3, ("sdb3", "start"): 3180544, ("sdb3", "size"): 2000 * 1024 * 1024 * 2}


class TailTests(unittest.TestCase):
    def target(self, disk=STICK, sysfs=SYSFS, holders=()):
        with patch.object(i, "output", return_value="/dev/sdb2"), \
             patch.object(i, "live_disk", return_value="sdb"), \
             patch.object(i, "disks", return_value=[disk]), \
             patch.object(i, "sysfs", side_effect=lambda n, f: sysfs[(n, f)]), \
             patch.object(i, "holders", return_value=list(holders)):
            return i.tail_target()

    def test_picks_only_the_partition_after_the_installer(self):
        disk, part = self.target()
        self.assertEqual((disk["name"], part["name"]), ("sdb", "sdb3"))

    def test_refuses_unsafe_layouts(self):
        kids = STICK["children"]
        extra = {**SYSFS, ("sdb4", "partition"): 4, ("sdb4", "start"): 9 << 30, ("sdb4", "size"): 1}
        cases = {
            "not usb": dict(STICK, tran="sata"),
            "read only": dict(STICK, ro=True),
            "no serial": dict(STICK, serial=" "),
            "two after": dict(STICK, children=kids + [{"name": "sdb4", "mountpoints": [None]}]),
            "nothing after": dict(STICK, children=kids[:2]),
            "in use": dict(STICK, children=kids[:2] + [{"name": "sdb3", "mountpoints": ["/mnt"]}]),
            "has children": dict(STICK, children=kids[:2] + [{"name": "sdb3", "mountpoints": [None],
                                                            "children": [{"name": "x"}]}]),
        }
        for name, disk in cases.items():
            with self.subTest(name), self.assertRaises(RuntimeError):
                self.target(disk, extra)
        with self.subTest("busy"), self.assertRaisesRegex(RuntimeError, "busy"):
            self.target(holders=["dm-0"])
        with self.subTest("too small"), self.assertRaisesRegex(RuntimeError, "too small"):
            self.target(sysfs={**SYSFS, ("sdb3", "size"): 1 << 20})
        with self.subTest("before the installer"), self.assertRaisesRegex(RuntimeError, "overlaps"):
            self.target(sysfs={**SYSFS, ("sdb3", "start"): 40000})

    def test_tail_keeps_the_partition_table(self):
        part = STICK["children"][2]
        calls = []
        root = i.root_size({"size": SYSFS[("sdb3", "size")] * 512})
        sizes = {"sdb3": i.ESP, "sdb4": root, "sdb5": i.SCRATCH}
        with patch.object(i, "confirm_drive"), patch.object(i, "run", side_effect=lambda *a, **k: calls.append(a)), \
             patch.object(i.sp, "run"), \
             patch.object(i, "sysfs", side_effect=lambda n, f: SYSFS[(n, f)]), \
             patch.object(i, "output", side_effect=lambda *a: "sdb" if "PKNAME" in a[-2] else str(sizes[a[-1][-4:]])):
            parts, nums = i.prepare_tail(STICK, part, "13", root)
        self.assertEqual((parts, nums), (["/dev/sdb3", "/dev/sdb4", "/dev/sdb5"], (3, 4, 5)))
        sgdisk = next(c for c in calls if c[0] == "sgdisk")
        self.assertNotIn("-o", sgdisk)
        self.assertIn("3:3180544:+200M", sgdisk)
        self.assertIn(f"4:0:+{root // i.GIB}G", sgdisk)
        self.assertEqual(sgdisk[1:3], ("-d", "3"))


ESP_T, MSR_T, NTFS_T, REC_T = ("C12A7328-F81F-11D2-BA4B-00A0C93EC93B", "E3C9E316-0B5C-4DB8-817D-F92DF00215AE",
                               "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7", "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC")
LINUX_T = "0FC63DAF-8483-4772-8E79-3D69D8477DE4"


def layout(*parts, last=None):
    rows = [{"num": n, "start": s, "size": z, "type": ty, "uuid": f"U{n}", "name": nm} for n, s, z, ty, nm in parts]
    return {"first": 34, "last": last if last is not None else 1000 * 1024 * 2048 - 34, "parts": rows}


MIB_S = 2048  # sectors per MiB
GIB_S = 1024 * MIB_S
WINDOWS = layout((1, 2048, 100 * MIB_S, ESP_T, "EFI system partition"), (2, 2048 + 100 * MIB_S, 16 * MIB_S, MSR_T, "Microsoft reserved"),
                 (3, 2048 + 116 * MIB_S, 200 * GIB_S, NTFS_T, "Basic data partition"),
                 (4, 2048 + 116 * MIB_S + 200 * GIB_S, 700 * MIB_S, REC_T, "Recovery"), last=512 * GIB_S - 34)
LINUX = layout((1, 2048, 512 * MIB_S, ESP_T, "ESP"), (2, 2048 + 512 * MIB_S, 100 * GIB_S, LINUX_T, "root"),
               (3, 2048 + 512 * MIB_S + 300 * GIB_S, 50 * GIB_S, LINUX_T, "home"), last=512 * GIB_S - 34)


class NetworkTests(unittest.TestCase):
    def test_only_externally_managed_ethernet_is_reactivated(self):
        listing = "enp0s2:ethernet:connected (externally)\nwlo1:wifi:connected (externally)\nlo:loopback:connected (externally)\n" \
                  "enp3s0:ethernet:connected\nenx1:ethernet:disconnected"
        self.assertEqual(i.external_devices(listing), ["enp0s2"])
        self.assertEqual(i.external_devices(""), [])


class BesideTests(unittest.TestCase):
    def test_windows_disk_with_free_space_at_the_end(self):
        regions = i.free_regions(WINDOWS)
        self.assertEqual(len(regions), 1)
        r = regions[0]
        end = 2048 + 116 * MIB_S + 200 * GIB_S + 700 * MIB_S
        self.assertEqual(r["start"], -(-end // 2048) * 2048)
        self.assertEqual(r["start"] % 2048, 0)
        self.assertGreater(r["sectors"] * 512, 250 * i.GIB)
        self.assertIsNone(r["partition"])

    def test_linux_disk_with_a_gap_in_the_middle(self):
        regions = i.free_regions(LINUX)
        starts = [r["start"] for r in regions]
        self.assertIn(2048 + 512 * MIB_S + 100 * GIB_S, starts)  # the 200 GiB hole between root and home
        self.assertEqual(len(regions), 2)
        hole = regions[0]
        self.assertGreaterEqual(hole["sectors"] * 512, 199 * i.GIB)
        self.assertLessEqual(hole["start"] + hole["sectors"], LINUX["parts"][2]["start"])

    def test_too_small_or_no_free_space(self):
        small = layout((1, 2048, 100 * MIB_S, ESP_T, "ESP"), (2, 2048 + 100 * MIB_S, 20 * GIB_S, NTFS_T, "d"), last=60 * GIB_S)
        self.assertEqual(i.free_regions(small), [])
        full = layout((1, 2048, 100 * MIB_S, ESP_T, "ESP"), (2, 2048 + 100 * MIB_S, 300 * GIB_S - 100 * MIB_S - 2048 - 20, NTFS_T, "d"),
                      last=300 * GIB_S - 35)
        self.assertEqual(i.free_regions(full), [])

    def test_only_empty_non_system_partitions_are_offered(self):
        t = layout((1, 2048, 100 * MIB_S, ESP_T, "ESP"), (2, 2048 + 100 * MIB_S, 150 * GIB_S, NTFS_T, "old"),
                   (3, 2048 + 100 * MIB_S + 150 * GIB_S, 150 * GIB_S, ESP_T, "empty esp"), last=301 * GIB_S)
        got = i.empty_partitions(t, lambda n: True)
        self.assertEqual([g["partition"] for g in got], [2])  # the ESP-type ones are never reused
        self.assertEqual(i.empty_partitions(t, lambda n: False), [])

    def test_unsupported_tables_are_refused(self):
        with patch.object(i, "output", return_value=json.dumps({"partitiontable": {"label": "dos", "partitions": []}})):
            with self.assertRaisesRegex(RuntimeError, "GPT"):
                i.gpt("/dev/sda")

    def test_layout_stays_inside_the_space(self):
        region = {"start": 4096, "sectors": 300 * GIB_S, "partition": None}
        root = i.root_size({"size": 300 * i.GIB}, "default")
        esp, mac, scratch = i.plan_layout(region, root)
        self.assertEqual(esp[0], 4096)
        self.assertEqual(esp[1] + 1, mac[0])
        self.assertEqual(mac[1] + 1, scratch[0])
        self.assertEqual(scratch[1], 4096 + 300 * GIB_S - 1)
        self.assertEqual((esp[1] - esp[0] + 1) * 512, i.ESP)
        self.assertEqual((mac[1] - mac[0] + 1) * 512, root)
        with self.assertRaisesRegex(RuntimeError, "too small"):
            i.plan_layout({"start": 4096, "sectors": 80 * GIB_S, "partition": None}, 64 * i.GIB)

    def test_numbers_and_unchanged_check(self):
        self.assertEqual(i.new_numbers(WINDOWS), (5, 6, 7))
        self.assertEqual(i.new_numbers(layout((1, 2048, 1, "A", ""), (3, 4096, 1, "A", "")), None), (2, 4, 5))
        self.assertEqual(i.new_numbers(WINDOWS, 3), (3, 5, 6))
        added = {**WINDOWS, "parts": WINDOWS["parts"] + [{"num": 5, "start": 1 << 30, "size": 1, "type": "X", "uuid": "N", "name": ""}]}
        self.assertTrue(i.unchanged(WINDOWS, added))
        moved = {**WINDOWS, "parts": [dict(p, start=p["start"] + (2048 if p["num"] == 3 else 0)) for p in WINDOWS["parts"]]}
        self.assertFalse(i.unchanged(WINDOWS, moved))
        gone = {**WINDOWS, "parts": [p for p in WINDOWS["parts"] if p["num"] != 4]}
        self.assertFalse(i.unchanged(WINDOWS, gone))
        self.assertTrue(i.unchanged(WINDOWS, gone, removed=4))

    def test_candidates_skip_other_disks(self):
        base = dict(EMPTY, pttype="gpt", size=512 * i.GIB)
        disks = [base, dict(base, name="sdb", tran="usb"), dict(base, name="sdc", pttype=None), dict(base, name="sda", rm=True),
                 dict(base, name="sdd", serial=" "), dict(base, name="nvme1n1", hotplug=True)]
        with patch.object(i, "gpt", return_value=WINDOWS):
            found = i.beside_candidates(disks)
        self.assertEqual([d["name"] for d, _, _ in found], ["nvme0n1"])
        with patch.object(i, "gpt", return_value=WINDOWS):
            self.assertEqual(i.beside_candidates(disks, live="nvme0n1"), [])

    def run_prepare(self, region, tables, sizes=None):
        calls = []
        disk = dict(EMPTY, pttype="gpt", size=512 * i.GIB)
        root = i.root_size({"size": region["sectors"] * 512}, "default")
        lengths = iter([i.ESP, root, 100 * i.GIB])
        with patch.object(i, "confirm_drive"), patch.object(i, "gpt", side_effect=tables), \
             patch.object(i, "partition_is_blank", return_value=True), \
             patch.object(i, "run", side_effect=lambda *a, **k: calls.append(a)), patch.object(i.sp, "run"), \
             patch.object(i, "output", side_effect=lambda *a: str(next(lengths))):
            result = i.prepare_beside(disk, "13", region, root)
        return result, calls, root

    def after(self, base, nums, region_part=None):
        extra = [{"num": n, "start": 1 << 29 + n, "size": 1, "type": "X", "uuid": f"N{n}", "name": ""} for n in nums]
        keep = [p for p in base["parts"] if p["num"] != region_part]
        return {**base, "parts": keep + extra}

    def test_prepare_only_adds_partitions_in_free_space(self):
        region = i.free_regions(WINDOWS)[0]
        (parts, nums), calls, root = self.run_prepare(region, [WINDOWS, self.after(WINDOWS, (5, 6, 7))])
        self.assertEqual(nums, (5, 6, 7))
        sg = next(c for c in calls if c[0] == "sgdisk")
        self.assertNotIn("-o", sg)
        self.assertNotIn("-d", sg)
        self.assertNotIn("-Z", sg)
        self.assertNotIn("-g", sg)
        self.assertEqual(sum(1 for a in sg if a == "-n"), 3)
        # every new partition starts and ends inside the free space
        for a in sg:
            if isinstance(a, str) and a.count(":") == 2 and a[0].isdigit():
                n, lo, hi = a.split(":")
                self.assertGreaterEqual(int(lo), region["start"])
                self.assertLess(int(hi), region["start"] + region["sectors"])

    def test_prepare_replaces_only_the_empty_partition_it_was_given(self):
        t = layout((1, 2048, 100 * MIB_S, ESP_T, "ESP"), (2, 2048 + 100 * MIB_S, 200 * GIB_S, NTFS_T, "ntfs"),
                   (3, 2048 + 100 * MIB_S + 200 * GIB_S, 250 * GIB_S, NTFS_T, "empty"), last=500 * GIB_S)
        region = {"start": t["parts"][2]["start"], "sectors": t["parts"][2]["size"], "partition": 3}
        (parts, nums), calls, root = self.run_prepare(region, [t, self.after(t, (3, 4, 5), 3)])
        self.assertEqual(nums, (3, 4, 5))
        sg = next(c for c in calls if c[0] == "sgdisk")
        self.assertEqual([sg[k + 1] for k, a in enumerate(sg) if a == "-d"], ["3"])

    def test_prepare_stops_when_an_existing_partition_changed(self):
        region = i.free_regions(WINDOWS)[0]
        bad = self.after({**WINDOWS, "parts": [dict(p, size=p["size"] - 2048) if p["num"] == 3 else p for p in WINDOWS["parts"]]}, (5, 6, 7))
        with self.assertRaisesRegex(RuntimeError, "existing partition changed"):
            self.run_prepare(region, [WINDOWS, bad])

    def test_prepare_refuses_if_the_space_is_gone(self):
        region = i.free_regions(WINDOWS)[0]
        taken = {**WINDOWS, "parts": WINDOWS["parts"] + [{"num": 5, "start": region["start"] + 2048, "size": 100 * GIB_S, "type": "X", "uuid": "N", "name": ""}]}
        with self.assertRaisesRegex(RuntimeError, "disk changed"):
            self.run_prepare(region, [taken, taken])

    def test_boot_entry_leaves_the_boot_order_alone(self):
        calls = []

        def fake(cmd, **k):
            calls.append(cmd)
            # an older installation's entry is listed first, before and after
            new = "Boot0007* Anathema\tHD(5,GPT)" if "--create-only" in cmd else ""
            return type("R", (), {"returncode": 0, "stdout": "BootCurrent: 0001\nBoot0002* Anathema\tHD(1,GPT)\n" + new})()
        with patch.object(i.sp, "run", side_effect=fake):
            i.boot_entry("/dev/nvme0n1", 5)
        self.assertIn("--create-only", calls[1])
        self.assertEqual(calls[2], ["efibootmgr", "--bootnext", "0007"])
        self.assertFalse(any("--bootorder" in c or "-o" in c for c in calls))

    def test_a_number_the_boot_order_still_lists_is_not_taken(self):
        calls = []

        def fake(cmd, **k):
            calls.append(cmd)
            out = "BootNext: 0002\nBootCurrent: 0008\nBootOrder: 0000,0001\nBoot0001* Windows Boot Manager\tHD(1,GPT)"
            return type("R", (), {"returncode": 0, "stdout": out})()
        with patch.object(i.sp, "run", side_effect=fake), patch("builtins.print"):
            i.boot_entry("/dev/nvme0n1", 1)
        self.assertEqual(calls[1][calls[1].index("--bootnum") + 1], "0003")

    def test_no_boot_entry_is_guessed(self):
        calls = []

        def fake(cmd, **k):
            calls.append(cmd)
            return type("R", (), {"returncode": 0, "stdout": "Boot0002* Anathema\tHD(1,GPT)"})()
        with patch.object(i.sp, "run", side_effect=fake), patch("builtins.print"):
            i.boot_entry("/dev/nvme0n1", 1)
        self.assertFalse(any("--bootnext" in c for c in calls))


class TimeZone(unittest.TestCase):
    ZONES = ["Europe/Berlin", "America/Chicago", "America/New_York"]

    def test_a_city_or_the_whole_name_is_taken(self):
        for typed, zone in [("Europe/Berlin", "Europe/Berlin"), ("europe/berlin", "Europe/Berlin"),
                            ("chicago", "America/Chicago"), ("New York", "America/New_York"), ("Atlantis", None)]:
            self.assertEqual(i.find_zone(typed, self.ZONES), zone, typed)

    def test_return_keeps_the_computers_zone_and_without_one_it_asks_again(self):
        with patch("os.path.realpath", return_value="/usr/share/zoneinfo/America/Chicago"), patch("builtins.input", return_value=""):
            self.assertEqual(i.ask_time_zone(self.ZONES), "America/Chicago")
        with patch("os.path.realpath", return_value="/usr/share/zoneinfo/Etc/UTC"), \
                patch("builtins.input", side_effect=["", "nowhere", "berlin"]) as asked, patch("builtins.print"):
            self.assertEqual(i.ask_time_zone(self.ZONES), "Europe/Berlin")
            self.assertEqual(asked.call_count, 3)


def left_behind(names=i.OUR_NAMES, types=(i.LINUX, i.LINUX, i.LUKS), fs=(None, None, None), **over):
    """What `prepare` leaves when the installation stops: the drive as lsblk shows it, and its table."""
    kids = [{"name": f"nvme0n1p{n}", "fstype": f, "mountpoints": [None]} for n, f in enumerate(fs, 1)]
    parts = [{"num": n, "start": n * 4096, "size": 2048, "type": t, "uuid": str(n), "name": name}
             for n, (name, t) in enumerate(zip(names, types), 1)]
    return {**EMPTY, "model": "Disk", "pttype": "gpt", "children": kids, **over}, {"first": 34, "last": 10**9, "parts": parts}


class StartOverTests(unittest.TestCase):
    def is_ours(self, *a, usb=False, live=None, **k):
        d, t = left_behind(*a, **k)
        with patch.object(i, "gpt", return_value=t):
            return i.unfinished(d, usb, live)

    def test_only_our_three_unfinished_partitions(self):
        self.assertTrue(self.is_ours())
        self.assertTrue(self.is_ours(fs=("vfat", "apfs", None)))
        efi, apfs = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B", "7C3457EF-0000-11AA-AA11-00306543ECAC"
        for k in [
            dict(types=(efi, apfs, i.LUKS)), dict(types=(i.LINUX, i.LINUX, i.LINUX)), dict(names=("", "", "")),
            dict(names=("Anathema EFI", "Anathema macOS", "Data")), dict(fs=(None, "ext4", None)),
            dict(fs=(None, None, "crypto_LUKS")), dict(fs=("ntfs", None, None)), dict(pttype="dos"), dict(ro=True),
            dict(tran="usb"), dict(serial=None), dict(rm=True), dict(mountpoints=["/"]),
        ]:
            with self.subTest(k):
                self.assertFalse(self.is_ours(**k))
        # two partitions (a finished installation), four, or one in use
        d, t = left_behind()
        four = d["children"] + [{"name": "nvme0n1p4", "fstype": None, "mountpoints": [None]}]
        used = [dict(d["children"][0], mountpoints=["/mnt"])] + d["children"][1:]
        held = d["children"][:2] + [dict(d["children"][2], children=[{"name": "ana-build"}])]
        for kids in (d["children"][:2], four, used, held):
            with patch.object(i, "gpt", return_value=t):
                self.assertFalse(i.unfinished(dict(d, children=kids)))

    def start(self, answers, before=None, after=None, gens=("13", "13")):
        d, t = left_behind()
        before = d if before is None else before
        shown = iter([[before], [before if after is None else after]])
        with patch.object(i, "live_disk", return_value="sda"), patch.object(i, "disks", side_effect=lambda: next(shown)), \
             patch.object(i, "gpt", return_value=t), patch.object(i, "holders", return_value=[]), patch("builtins.print"), \
             patch.object(i, "generation", side_effect=list(gens)), patch("builtins.input", side_effect=answers), \
             patch.object(i, "run") as command:
            try:
                i.start_over()
            except RuntimeError as e:
                command.assert_not_called()
                return str(e)
            return [c.args for c in command.call_args_list]

    def test_the_name_has_to_be_typed(self):
        phrase = "START OVER nvme0n1 " + EMPTY["serial"][-6:]
        self.assertEqual(self.start(["nvme0n1", phrase]), [
            ("wipefs", "--all", "/dev/nvme0n1p1", "/dev/nvme0n1p2", "/dev/nvme0n1p3"), ("sgdisk", "--zap-all", "/dev/nvme0n1"),
            ("udevadm", "settle")])
        self.assertEqual(self.start(["nvme0n1", "yes"]), "Cancelled")
        self.assertEqual(self.start(["nvme0n1", phrase.lower()]), "Cancelled")
        self.assertEqual(self.start([""]), "No drive selected")
        self.assertEqual(self.start(["sda"]), "No drive selected")

    def test_another_drive_in_its_place_is_left_alone(self):
        d, _ = left_behind()
        phrase = "START OVER nvme0n1 " + EMPTY["serial"][-6:]
        self.assertIn("changed", self.start(["nvme0n1", phrase], after=dict(d, serial="other")))
        self.assertIn("replaced", self.start(["nvme0n1", phrase], gens=("13", "14")))
        self.assertIn("No drive holds", self.start([], before=dict(d, name="sda", tran="sata")))
        self.assertIn("No drive holds", self.start([], before=EMPTY))


if __name__ == "__main__":
    unittest.main()
