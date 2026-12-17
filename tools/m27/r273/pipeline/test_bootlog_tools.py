import plistlib
from pathlib import Path
import struct
import tempfile
import unittest

from bootlog_tools import M27_BUILD, TOOLS, check, machox


def header(cpu):
    return struct.pack("<8I", machox.MH_MAGIC_64, cpu, 0, machox.MH_EXECUTE, 0, 0, 0, 0)


class BootlogTools(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.version = self.root / "System/Library/CoreServices/SystemVersion.plist"
        self.version.parent.mkdir(parents=True)
        self.version.write_bytes(plistlib.dumps({"ProductBuildVersion": M27_BUILD}))
        for rel in TOOLS:
            path = self.root / rel
            path.parent.mkdir(exist_ok=True, parents=True)
            path.write_bytes(header(machox.CPU_X86_64))

    def test_translates_only_arm_and_checks_the_result(self):
        self.assertEqual(check(self.root), [])
        (self.root / TOOLS[0]).write_bytes(header(machox.CPU_ARM64))
        self.assertEqual(check(self.root), [TOOLS[0]])
        (self.root / "list.tsv").write_text(TOOLS[0] + "\tdiskutil.x86\n")
        (self.root / "diskutil.x86").write_bytes(header(machox.CPU_ARM64))
        with self.assertRaises(ValueError):
            check(self.root, self.root)
        (self.root / "diskutil.x86").write_bytes(header(machox.CPU_X86_64))
        self.assertEqual(check(self.root, self.root), [])

    def test_missing_utility_and_wrong_build_fail(self):
        (self.root / TOOLS[1]).unlink()
        with self.assertRaises(FileNotFoundError):
            check(self.root)
        self.version.write_bytes(plistlib.dumps({"ProductBuildVersion": "other"}))
        with self.assertRaisesRegex(ValueError, M27_BUILD):
            check(self.root)


if __name__ == "__main__":
    unittest.main()
