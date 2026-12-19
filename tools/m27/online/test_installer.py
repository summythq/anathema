"""No root, real disks, network, or Apple installer required."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import installer as i


EMPTY = {"name": "nvme0n1", "serial": "test-123456", "type": "disk", "tran": "nvme",
         "size": i.MIN_DISK, "log-sec": 512, "rm": False, "ro": False, "hotplug": False,
         "mountpoints": [None], "pttype": None, "fstype": None}


class GuardTests(unittest.TestCase):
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


class ShareBootFilesTests(unittest.TestCase):
    def tree(self, root):
        for name, data in (("EFI/BOOT/BOOTX64.EFI", b"loader"), ("anathema/xkernel", b"kernel"),
                           ("anathema/xkc.bin", b"kc"), ("anathema/xargs.txt", b"-v")):
            f = Path(root) / "tree" / name
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_bytes(data)
        return Path(root) / "tree"

    def test_copies_to_the_installer_partition_and_remounts_read_only(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(i, "note"):
            tree, medium, calls = self.tree(tmp), Path(tmp) / "medium", []
            medium.mkdir()
            with patch.object(i, "run", side_effect=lambda *a, **k: calls.append(a)):
                i.share_boot_files(tree, medium)
            self.assertEqual((medium / "EFI/anathema/BOOTX64.EFI").read_bytes(), b"loader")
            self.assertEqual((medium / "anathema/xkernel").read_bytes(), b"kernel")
            self.assertEqual((medium / "anathema/xargs.txt").read_bytes(), b"-v")
            self.assertEqual(calls[0], ("mount", "-o", "remount,rw", medium))
            self.assertEqual(calls[-1], ("mount", "-o", "remount,ro", medium))

    def test_goes_read_only_again_after_a_failed_copy(self):
        with tempfile.TemporaryDirectory() as tmp:
            tree, medium, calls = self.tree(tmp), Path(tmp) / "medium", []
            medium.mkdir()
            with patch.object(i, "run", side_effect=lambda *a, **k: calls.append(a)), \
                 patch.object(i.shutil, "copyfile", side_effect=OSError("disk full")):
                with self.assertRaises(OSError):
                    i.share_boot_files(tree, medium)
            self.assertEqual(calls[-1], ("mount", "-o", "remount,ro", medium))

    def test_refuses_without_room_before_touching_the_mount(self):
        with tempfile.TemporaryDirectory() as tmp:
            tree, medium = self.tree(tmp), Path(tmp) / "medium"
            medium.mkdir()
            free = type("U", (), {"free": 1024})()
            with patch.object(i, "run") as command, patch.object(i.shutil, "disk_usage", return_value=free):
                with self.assertRaisesRegex(RuntimeError, "room"):
                    i.share_boot_files(tree, medium)
            command.assert_not_called()

    def test_grub_entry_chainloads_from_the_installer_volume(self):
        cfg = (Path(__file__).parent / "grub.cfg").read_text()
        self.assertIn("chainloader /EFI/anathema/BOOTX64.EFI", cfg)
        self.assertNotIn("($mac)", cfg)


if __name__ == "__main__":
    unittest.main()
